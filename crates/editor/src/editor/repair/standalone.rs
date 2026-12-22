//! A generated photograph, visit host and interactive repair canvas without a workspace.
use super::{ManualRepair, Selection};
use crate::{
    application::test_support::with_application,
    canvas::Canvas,
    editor::{
        Activities, Document, GpuHandles, canvas,
        context::Context,
        correction,
        dialogs::Dialogs,
        editing::session::Editing,
        history::Direction::Undo,
        kittest_tests::offscreen_renderer,
        source,
        status::Status,
        tests::fixture_gpu,
        tool::{Tool, ToolHost},
        ui::test_support::pointer,
        viewer::Browser,
        workspace_input::WorkspaceInput,
    },
    photographic::stages::look::Looks,
    project_fixtures::ProjectFixture,
    rendering::{
        OutputTarget,
        preview::{PhotographRequest, PreviewRenderer},
    },
    source::SourceLoader,
};
use egui_kittest::Harness;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
fn a_released_stroke_preserves_intervening_edits_and_a_held_mask_belongs_only_to_the_visit() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |x, y| {
        if (31..33).contains(&x) && (31..33).contains(&y) {
            [8000; 3]
        } else {
            [16000; 3]
        }
    });
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    let photo = document.project.sources[0].id;
    let editing = Editing::new(document).unwrap();
    let loader = SourceLoader::new();
    let (device, queue) = fixture_gpu();
    let evaluation = crate::evaluation::Context::new(device, Default::default());
    let display = canvas::preview::Display::new(PreviewRenderer::new(
        evaluation.clone(),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ));
    let mut viewer = Browser::new(
        editing.reader(),
        display.photo_preview(),
        Some(crate::acquisition::Acquisition::new(
            loader.provider(None),
            Arc::new(crate::source::PixelCache::new(0)),
            None,
        )),
    );
    let correction = correction::State::default();
    let host = ToolHost::<dyn Tool>::default();
    let visit = host.another_scope();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input.clone());
    let status = Status::default();

    with_application((), |app| {
        let executor = app.access().executor();
        let cx = Context::new(executor.clone(), &activities, &dialogs, &status);
        viewer
            .select(photo, &executor, |result| {
                result.unwrap();
            })
            .unwrap();
        app.run_until(Duration::from_secs(30), |_| {
            !viewer.loading() && !viewer.preview().preparing_proxy()
        });
        let mut repair = ManualRepair::new(viewer.handle(), editing.writer(), visit.handle());
        let selection = Selection::default();
        repair
            .install(
                selection.clone(),
                source::Capture::new(
                    viewer.handle(),
                    editing.reader(),
                    None,
                    correction.handle(None),
                ),
                Some(GpuHandles {
                    evaluation,
                    queue: queue.clone(),
                }),
                input,
            )
            .unwrap();
        let tools = host.handle();
        let mut h = Harness::builder()
            .with_size(egui::vec2(512., 512.))
            .renderer(offscreen_renderer(device, queue))
            .build_ui_state(
                |ui, paint: &mut Option<canvas::Paint>| {
                    let (_, response) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                    let mut canvas = Canvas::new(ui, &response, None, OutputTarget::Srgb);
                    *paint = tools.canvas(&mut canvas, &cx);
                },
                None,
            );
        let center = h.state().as_ref().unwrap().layout.image.center();
        for pressed in [true, false] {
            h.input_mut().events.extend(pointer(center, pressed));
            h.step();
        }
        assert!(editing.accepted().repairs(photo).is_none());
        assert_eq!(editing.label(Undo), None);
        let writer = editing.writer();
        let mut edit = writer.edit("Baseline").unwrap();
        edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.5)
            .unwrap();
        writer.commit(edit).unwrap();
        let graded = editing.accepted();
        app.run_until(Duration::from_secs(30), |_| {
            editing.accepted().repairs(photo).is_some()
        });
        let accepted = editing.accepted();
        let repairs = accepted
            .repairs(photo)
            .unwrap_or_else(|| panic!("{}", status.get()))
            .repairs();
        assert_eq!(repairs.len(), 1);
        assert!(repairs[0].mask.contains([32, 32]));
        assert_eq!(selection.get(&accepted, photo), Some(repairs[0].id));
        assert_eq!(accepted.project.input, graded.project.input);
        // Acceptance can precede presentation: the previous frame stays visible
        // while the repaired image or its display conversion is in flight.
        let expected = PhotographRequest::Recipe(Arc::new(accepted.image_recipe(photo).unwrap()));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            app.pump();
            h.step();
            h.render().unwrap();
            if let Some(frame) = &h.state().as_ref().unwrap().displayed
                && frame.view().matches_photograph(&expected)
            {
                assert_eq!(frame.view().capture().recipe().unwrap().repairs, repairs);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "repaired frame not submitted: {}",
                status.get()
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        h.input_mut()
            .events
            .push(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
        h.input_mut().events.extend(pointer(center, true));
        h.step();
        h.hover_at(center + egui::vec2(48., 0.));
        h.step();
        let (id, draft) = tools.roll_preview().images.photograph.unwrap();
        assert_eq!(id, photo);
        assert_ne!(draft.repairs[0].mask, repairs[0].mask);
        assert_eq!(editing.accepted().project, accepted.project);

        // A standalone host can retain the draft past its view. Even another
        // visit to the same source must not inherit the draft on its card.
        viewer.reset(Some(photo));
        assert!(host.occupied());
        assert!(tools.roll_preview().images.photograph.is_none());
        assert!(!repair.available());
        drop(visit);
        assert!(!host.occupied());
        assert!(tools.roll_preview().images.photograph.is_none());
        assert!(editing.restore(Undo).unwrap().is_some());
        assert_eq!(editing.accepted().project, graded.project);
    });
    loader.close();
}
