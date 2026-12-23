//! Selection, original-sample measurement and publication without a workspace.
use super::{Context, GpuHandles, Picker, WhiteBalance, measurement::testing::Gate};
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
        prepare_source, source,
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
    Apply,
    Cancel,
    Revisit,
}

#[test]
fn film_balance_measures_current_light_and_requires_the_original_visit() {
    exercise(super::FILM_BASELINE);
}

#[test]
fn layer_balance_measures_current_light_and_requires_the_original_visit() {
    exercise(super::LAYER);
}

fn exercise(display: super::Display) {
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
    for finish in [Finish::Apply, Finish::Cancel, Finish::Revisit] {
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
        let wb = WhiteBalance {
            picker: picker.clone(),
            viewer: viewer.handle(),
            source: source::Capture::new(
                viewer.handle(),
                editing.reader(),
                None,
                correction.handle(None),
            ),
            writer: editing.writer(),
            gpu: Some(gpu.clone()),
            gate: Some(gate.clone()),
        };
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = Dialogs::new(input);
        let status = Status::default();

        with_application((), |app| {
            let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
            let task = if display == super::LAYER {
                let selection = layers.hold_selection();
                cx.spawn(async move |cx| wb.pick_layer(&cx, selection).await)
            } else {
                cx.spawn(async move |cx| wb.pick_film_baseline(&cx).await)
            }
            .unwrap();
            app.pump();
            assert_eq!(picker.display(), Some(display));
            picker.set_region(Some(patch));
            tools.action(Action::Primary, &cx);
            assert!(!host.occupied());
            assert!(!activities.has_modal());

            // Apply has delivered coverage but the caller has not resumed yet.
            let writer = editing.writer();
            let mut edit = writer.edit("Film base").unwrap();
            edit.update(|project| project.set_dmin(Some([0.25; 3])))
                .unwrap();
            writer.commit(edit).unwrap();
            let worker = gate.next(app);
            assert!(activities.has_modal());

            let mut edit = writer.edit("Exposure").unwrap();
            edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
                .unwrap();
            writer.commit(edit).unwrap();
            let before = editing.accepted();
            match finish {
                Finish::Apply => {}
                Finish::Cancel => activities.view().unwrap().request_cancel(),
                Finish::Revisit => viewer.reset(Some(photo)),
            }
            worker.run();
            app.run_until(Duration::from_secs(10), |_| task.is_finished());
            assert!(!activities.has_modal());
            if matches!(finish, Finish::Apply) {
                let recipe = viewer.photograph().unwrap();
                assert_eq!(recipe.baseline.exposure, 0.75);
                let light =
                    crate::scan::ImageSource::from_recipe(&ready.developed, &recipe.neutral)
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
        });
    }
    loader.close();
}
