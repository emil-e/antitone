//! Real detector, review surfaces and editing session without a workspace.
use super::{
    Context, GpuHandles, Phase, PreviewRenderer, RepairOrigin, Review, Services, canvas,
    correction, tool, ui,
};
use crate::{
    application::test_support::with_application,
    canvas::Canvas,
    capture::CaptureLoader,
    editor::{
        Activities, Document, dialogs::Dialogs, editing::session::Editing,
        history::Direction::Undo, kittest_tests::offscreen_renderer, status::Status,
        tests::fixture_gpu, viewer::Browser, workspace_input::WorkspaceInput,
    },
    photographic::stages::look::Looks,
    project_fixtures::ProjectFixture,
    rendering::OutputTarget,
};
use egui_kittest::{Harness, kittest::Queryable};
use std::{path::PathBuf, sync::Arc, time::Duration};

const WAIT: Duration = Duration::from_secs(30);

fn dust_pair() -> Document {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw/dust-pair.dng");
    let mut document = Document::default();
    document.import(&[path]).unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    document
}

#[test]
fn inspect_candidates_cancel_creation_then_approve_and_undo_the_batch() {
    let document = dust_pair();
    let photo = document.project.photos[0].id;
    let editing = Editing::new(document).unwrap();
    let loader = CaptureLoader::new();
    let (device, queue) = fixture_gpu();
    let evaluation = crate::evaluation::Context::new(device, Default::default());
    let display = canvas::preview::Display::new(PreviewRenderer::new(
        evaluation.clone(),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ));
    let mut viewer = Browser::new(
        editing.writer(),
        display.photo_preview(),
        Some(crate::acquisition::Acquisition::new(
            loader.provider(None),
            Arc::new(crate::capture::PixelCache::new(0)),
            None,
        )),
    );
    let correction = correction::State::default();
    let host = tool::ToolHost::default();
    let tools = host.handle();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input);
    let status = Status::default();

    with_application((), |app| {
        let executor = app.access().executor();
        let cx = Context::new(executor.clone(), &activities, &dialogs, &status);
        viewer
            .select(photo, &executor, |result| {
                result.unwrap();
            })
            .unwrap();
        app.run_until(WAIT, |_| {
            !viewer.loading() && !viewer.preview().preparing_proxy()
        });
        let services = Services {
            detector: crate::inference::find_dust(),
            provider: None,
            renderer: display.renderer.clone(),
            gpu: Some(GpuHandles {
                evaluation: evaluation.clone(),
                queue: queue.clone(),
            }),
            correction: correction.handle(None),
        };
        let writer = editing.writer();
        let pending = writer.edit("Pending adjustment").unwrap();
        let review = Review::open(&viewer, writer.clone(), services, &tools, &cx).unwrap();
        assert!(activities.has_modal());
        app.run_until(WAIT, |_| !activities.has_modal());
        review.borrow_mut().sensitivity = 100.;
        let primary = || {
            let presentation = tools.presentation().unwrap();
            let action = presentation
                .actions
                .primary()
                .unwrap_or_else(|| panic!("{}", status.get()));
            assert!(action.enabled);
            action.label.clone()
        };
        assert_eq!(primary(), "Create 2 repairs");
        let mut h = Harness::builder()
            .with_size(egui::vec2(840., 480.))
            .renderer(offscreen_renderer(device, queue))
            .build_ui(|ui| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                egui::Panel::right("review")
                    .exact_size(320.)
                    .show(ui, |ui| {
                        ui::inspector_spacing(ui);
                        tools.drawer(&mut ui::DrawerBody::new(ui), &cx);
                    });
                let (_, response) =
                    ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                let mut canvas = Canvas::new(ui, &response, None, OutputTarget::Srgb);
                tools.canvas(&mut canvas, &cx).unwrap();
            });
        app.run_until(WAIT, |_| {
            let review = review.borrow();
            let phase = review.phase.borrow();
            let Phase::Choosing(choice) = &*phase else {
                return false;
            };
            choice
                .candidates
                .iter()
                .all(|candidate| candidate.thumbnail.as_ref().is_some_and(Result::is_ok))
        });
        h.step();
        h.render().unwrap();
        assert_eq!(viewer.viewport().zoom, None);
        h.get_by_label("Inspect candidate 1").click();
        h.step();
        assert_eq!(viewer.viewport().zoom, Some(1.));
        h.get_by_label("#2").click();
        h.step();
        assert_eq!(primary(), "Create 1 repair");
        assert!(writer.owns(&pending));
        tools.action(tool::Action::Primary, &cx);
        assert!(!writer.owns(&pending));
        activities.view().unwrap().request_cancel();
        app.run_until(WAIT, |_| !activities.has_modal());
        assert_eq!(primary(), "Create 1 repair");
        assert!(editing.accepted().repairs(photo).is_none());
        assert_eq!(editing.label(Undo), None);
        h.get_by_label("#2").click();
        h.step();
        assert_eq!(primary(), "Create 2 repairs");
        drop(h);
        drop(review);

        // Approval cannot reload the scan or borrow a lease from the view.
        viewer.set_loaded(None);
        tools.action(tool::Action::Primary, &cx);
        assert!(activities.has_modal());
        let mut edit = writer.edit("Baseline").unwrap();
        edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.5)
            .unwrap();
        writer.commit(edit).unwrap();
        let graded = editing.accepted();
        app.run_until(WAIT, |_| !activities.has_modal());
        assert_eq!(primary(), "Create 2 repairs");
        assert_eq!(editing.accepted().project, graded.project);
        assert_eq!(editing.label(Undo), Some("Baseline"));

        // The new search must use accepted calibration, not a displaced preview.
        let mut preview = writer.edit("Film base").unwrap();
        preview
            .update(|project| project.set_dmin(Some([0.6; 3])))
            .unwrap();
        assert_ne!(editing.effective(), graded.project);
        tools.action(tool::Action::Primary, &cx);
        assert!(activities.has_modal());
        assert_eq!(editing.effective(), graded.project);
        app.run_until(WAIT, |_| !activities.has_modal());
        assert!(!host.occupied(), "{}", status.get());
        let accepted = editing.accepted();
        let repairs = accepted.repairs(photo).unwrap().repairs();
        assert_eq!(repairs.len(), 2);
        for point in [[96, 96], [224, 128]] {
            assert!(repairs.iter().any(
                |repair| repair.origin == RepairOrigin::Detected && repair.mask.contains(point)
            ));
        }
        assert_eq!(accepted.project.input, graded.project.input);
        assert_eq!(editing.restore(Undo).unwrap().unwrap().photo, Some(photo));
        assert_eq!(editing.accepted().project, graded.project);
    });
    loader.close();
}

#[test]
fn a_retained_host_cannot_publish_after_revisiting_the_scan_or_closing_the_document() {
    let document = dust_pair();
    let id = document.project.photos[0].id;
    let editing = Editing::new(document).unwrap();
    let mut viewer = Browser::new(editing.writer(), Default::default(), None);
    viewer.reset(Some(id));
    let loader = CaptureLoader::new();
    let (device, queue) = fixture_gpu();
    let correction = correction::State::default();
    let detector = crate::inference::find_dust();
    let (provider, held) =
        crate::editor::source::provider_fixture::ProviderFixture::holding_after_acquisition(
            loader.provider(None),
            |_, _| true,
        );
    let services = || Services {
        detector: detector.clone(),
        provider: Some(provider.clone()),
        renderer: None,
        gpu: Some(GpuHandles {
            evaluation: crate::evaluation::Context::new(device, Default::default()),
            queue: queue.clone(),
        }),
        correction: correction.handle(None),
    };
    let host = tool::ToolHost::default();
    let tools = host.handle();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input);
    let status = Status::default();

    with_application((), |app| {
        let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
        Review::open(&viewer, editing.writer(), services(), &tools, &cx).unwrap();
        let request = held.wait_in(app, WAIT);
        activities.view().unwrap().request_cancel();
        app.run_until(WAIT, |_| !activities.has_modal());
        assert!(request.is_retired());
        assert!(!host.occupied());
        assert_eq!(status.get(), "Dust search cancelled");

        Review::open(&viewer, editing.writer(), services(), &tools, &cx).unwrap();
        let request = held.wait_in(app, WAIT);
        host.end();
        status.set("Dismissed");
        app.run_until(WAIT, |_| request.is_retired() && !activities.has_modal());
        assert_eq!(status.get(), "Dismissed");

        let review = Review::open(&viewer, editing.writer(), services(), &tools, &cx).unwrap();
        assert!(held.wait_in(app, WAIT).resume());
        app.run_until(WAIT, |_| !activities.has_modal());
        review.borrow_mut().sensitivity = 100.;
        drop(review);

        tools.action(tool::Action::Primary, &cx);
        assert!(activities.has_modal());
        drop(editing.writer().edit("Abandoned adjustment").unwrap());
        app.run_until(WAIT, |_| !activities.has_modal());
        assert!(status.get().contains("superseded"), "{}", status.get());
        assert!(host.occupied());
        assert!(editing.accepted().repairs(id).is_none());

        tools.action(tool::Action::Primary, &cx);
        assert!(activities.has_modal());
        viewer.reset(Some(id));
        status.set("Revisited");
        app.run_until(WAIT, |_| !activities.has_modal());
        assert_eq!(status.get(), "Revisited");
        assert!(!host.occupied());
        assert!(editing.accepted().repairs(id).is_none());
        assert_eq!(editing.label(Undo), None);

        Review::open(&viewer, editing.writer(), services(), &tools, &cx).unwrap();
        let request = held.wait_in(app, WAIT);
        drop(editing);
        status.set("Closed");
        assert!(request.resume());
        app.run_until(WAIT, |_| !activities.has_modal());
        assert_eq!(status.get(), "Closed");
        assert!(!host.occupied());
    });
    loader.close();
}
