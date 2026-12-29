//! Selection, original-sample measurement and publication without a workspace.
use super::{Context, GpuHandles, measurement::testing::Gate};
use crate::{
    application::test_support::with_application,
    coverage::Coverage,
    editor::{
        Activities, Document,
        adjustment_layers::Layers,
        correction,
        dialogs::Dialogs,
        editing::session::Editing,
        history::Direction,
        measurement,
        picking::Picker,
        prepare_source,
        status::Status,
        tests::fixture_gpu,
        tool::{Action, ToolHost},
        viewer::Browser,
        workspace_input::WorkspaceInput,
    },
    project_fixtures::ProjectFixture,
    raw::Rect,
    source::SourceLoader,
};
use glam::DVec3;
use std::{rc::Rc, time::Duration};

#[derive(Clone, Copy)]
enum Finish {
    Apply(f64),
    EditBeforeResume,
    EditDuringMeasurement,
    Cancel,
    Revisit,
}

#[test]
fn film_balance_measures_current_light_and_requires_the_original_visit() {
    exercise(
        super::FILM_BASELINE,
        &[Finish::Apply(0.), Finish::Cancel, Finish::Revisit],
    );
}

#[test]
fn layer_balance_measures_current_light_and_requires_the_original_visit() {
    exercise(
        super::LAYER,
        &[Finish::Cancel, Finish::Revisit, Finish::Apply(0.)],
    );
}

#[test]
fn submission_precedes_resumption_and_a_new_edit_revokes_either_balance_pick() {
    for display in [super::LAYER, super::FILM_BASELINE] {
        exercise(
            display,
            &[
                Finish::Apply(0.75),
                Finish::EditBeforeResume,
                Finish::EditDuringMeasurement,
            ],
        );
    }
}

fn exercise(display: super::Display, finishes: &[Finish]) {
    // Keep the cast inside the narrower Photo WB range as well as Film's.
    let file = crate::raw_fixture::bayer_dng_with_rgb([7400, 8000, 8400]);
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    document.project.set_dmin(Some([0.3, 0.25, 0.2]));
    document.project.input.scan_mut().unwrap().illumination =
        crate::processing::Illumination::NarrowbandRgb {};
    let photo = document.project.sources[0].id;
    let loader = SourceLoader::new();
    let ready = prepare_source(&document, photo, &loader, None);
    let area = ready.area();
    let patch = Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    let (device, queue) = fixture_gpu();
    let gpu = GpuHandles {
        evaluation: crate::evaluation::Context::new(device, Default::default()),
        queue: queue.clone(),
    };
    for &finish in finishes {
        let editing = Editing::new(document.clone()).unwrap();
        let mut viewer = Browser::new(editing.reader(), Default::default(), None);
        viewer.reset(Some(photo));
        viewer.set_loaded(Some(ready.clone()));
        let host = ToolHost::default();
        let tools = host.handle();
        let picker = Rc::new(Picker::new(viewer.handle(), tools.clone()));
        let layers = Layers::new(viewer.handle(), editing.writer(), tools.clone());
        let correction = correction::State::default();
        let gate = Gate::after_work();
        let wb = Rc::new(measurement::Visit {
            picker: picker.clone(),
            viewer: viewer.handle(),
            writer: editing.writer(),
            services: measurement::Services::new(correction.handle(None), None, Some(gpu.clone())),
            gate: Rc::new(Some(gate.clone()).into()),
        });
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = Dialogs::new(input);
        let status = Status::default();

        with_application((), |app| {
            let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
            let task = if display == super::LAYER {
                wb.start_layer(&cx, layers.hold_selection())
            } else {
                wb.start_film(&cx)
            }
            .unwrap();
            app.pump();
            assert_eq!(picker.display(), Some(display));
            picker.set_region(Some(patch));
            // An open picker owns the canvas, not the next edit.
            let writer = editing.writer();
            let mut edit = writer.edit("Film base").unwrap();
            edit.update(|project| project.set_dmin(Some([0.25; 3])))
                .unwrap();
            writer.commit(edit).unwrap();
            let exposure = |ev| {
                let mut edit = writer.edit("Exposure").unwrap();
                edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = ev)
                    .unwrap();
                writer.commit(edit).unwrap();
            };
            if let Finish::Apply(ev) = finish {
                exposure(ev);
            }
            tools.action(Action::Primary, &cx);
            assert!(!host.occupied());
            assert!(!activities.has_modal());
            assert!(!editing.busy());

            if matches!(finish, Finish::EditBeforeResume) {
                exposure(0.75);
                app.pump();
                assert!(task.is_finished() && !activities.has_modal());
                assert_eq!(editing.label(Direction::Undo), Some("Exposure"));
                return;
            }
            let worker = gate.next(app);
            assert!(activities.has_modal());
            match finish {
                Finish::Apply(_) => {}
                Finish::EditBeforeResume => unreachable!(),
                Finish::EditDuringMeasurement => {
                    exposure(0.75);
                    assert!(!worker.cancelled.is_cancelled());
                }
                Finish::Cancel => activities.view().unwrap().request_cancel(),
                Finish::Revisit => viewer.reset(Some(photo)),
            }
            let before = editing.accepted();
            worker.run();
            app.run_until(Duration::from_secs(10), |_| task.is_finished());
            assert!(!activities.has_modal());
            if let Finish::Apply(ev) = finish {
                let recipe = viewer.photograph().unwrap();
                assert_eq!(recipe.baseline.exposure, ev);
                let light = crate::scan::ImageSource::from_recipe(
                    &ready.capture,
                    &recipe.neutral,
                    &gpu.evaluation,
                    &gpu.queue,
                )
                .unwrap()
                .sample([area.x + 16, area.y + 16])
                .unwrap();
                let chroma = |rgb: DVec3| (rgb - DVec3::splat(rgb.y)).abs().max_element() / rgb.y;
                assert!(chroma(light) > 0.01);
                let corrected = if display == super::LAYER {
                    crate::color::wb_matrix(recipe.grade.layers()[0].grade.wb).unwrap() * light
                } else {
                    crate::color::film_wb_matrix(recipe.baseline.wb) * light
                };
                assert!(chroma(corrected) < 2e-6, "{corrected:?}: {}", status.get());
                editing.restore(Direction::Undo).unwrap().unwrap();
            }
            assert_eq!(editing.accepted().project, before.project);
            if matches!(finish, Finish::EditDuringMeasurement) {
                assert_eq!(editing.label(Direction::Undo), Some("Exposure"));
            }
        });
    }
    loader.close();
}
