//! The reference canvas and correction task share a document, not a photo visit.
use super::FlatField;
use crate::{
    application::test_support::{TestApplication, with_application},
    canvas::Canvas,
    editor::{
        Activities, Document,
        canvas::preview::Display,
        context::Context,
        correction,
        dialogs::Dialogs,
        editing::session::Editing,
        history::Direction::{Redo, Undo},
        kittest_tests::offscreen_renderer,
        status::Status,
        tests::fixture_gpu,
        tool::{Action, Tool, ToolHost, Tools},
        ui::test_support::pointer,
        viewer::ViewingSettings,
        workspace_input::WorkspaceInput,
    },
    photographic::stages::look::Looks,
    rendering::{OutputTarget, preview::PreviewRenderer},
    source::SourceLoader,
};
use egui_kittest::TestRenderer;
use std::{cell::RefCell, path::PathBuf, sync::Arc, time::Duration};

const WAIT: Duration = Duration::from_secs(30);

fn draw_support(app: &mut TestApplication<'_, ()>, tools: &Tools<dyn Tool>, cx: &Context<'_>) {
    let (device, queue) = fixture_gpu();
    let renderer = RefCell::new(offscreen_renderer(device, queue));
    let ctx = egui::Context::default();
    let paint = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640., 480.),
            )),
            events,
            ..Default::default()
        };
        let mut result = None;
        let mut output = ctx.run_ui(input, |ui| {
            let (_, response) =
                ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            let mut canvas = Canvas::new(ui, &response, None, OutputTarget::Srgb);
            result = tools.canvas(&mut canvas, cx);
        });
        let mut renderer = renderer.borrow_mut();
        renderer.handle_delta(&mut output.textures_delta);
        let frame = result?;
        let painted = frame.displayed?;
        assert!(painted.view().capture().is_inspection());
        assert!(painted.view().capture().correction_map().is_none());
        assert!(
            output
                .shapes
                .iter()
                .any(|s| matches!(s.shape, egui::Shape::Callback(_)))
        );
        renderer.render(&ctx, &output).unwrap();
        Some(frame.layout)
    };
    app.run_until(WAIT, |_| paint(vec![]).is_some());
    let layout = paint(vec![]).unwrap();
    // Drag through the centres of the first and last cells of the authored support.
    let start = layout.screen_point(egui::pos2(16.5, 16.5));
    let end = layout.screen_point(egui::pos2(367.5, 303.5));
    paint(pointer(start, true)).unwrap();
    paint(vec![egui::Event::PointerMoved(end)]).unwrap();
    paint(pointer(end, false)).unwrap();
}

#[test]
fn the_reference_closes_on_apply_but_the_component_owns_the_pending_correction() {
    let editing = Editing::new(Document::default()).unwrap();
    let before = editing.accepted();
    let correction = correction::State::default();
    let host = ToolHost::<dyn Tool>::default();
    let tools = host.handle();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input.clone());
    let status = Status::default();
    let loader = SourceLoader::new();
    let (device, queue) = fixture_gpu();
    let display = Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ));

    with_application((), |app| {
        let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
        let open = |app: &mut TestApplication<'_, ()>| {
            let mut flat = FlatField::new(
                ViewingSettings::default(),
                editing.writer(),
                host.handle(),
                correction.publisher(),
            );
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/raw/bare-light.dng");
            flat.open(
                path,
                Some([96, 80, 192, 160].into()),
                Some(crate::acquisition::Acquisition::new(
                    loader.provider(None),
                    Arc::new(crate::source::PixelCache::new(0)),
                    None,
                )),
                crate::editor::canvas::SourceView::new(&display),
                &cx,
            )
            .unwrap();
            app.run_until(WAIT, |_| !cx.has_modal());
            assert!(flat.active(), "{}", status.get());
            flat
        };

        // A consumer can bind before Apply and resolve the prepared map afterwards.
        let reader = correction.handle(None);
        let flat = open(app);
        draw_support(app, &tools, &cx);
        assert_eq!(editing.accepted().project, before.project);
        let actions = tools.presentation().unwrap().actions;
        assert!(actions.primary().unwrap().enabled);
        tools.action(Action::Primary, &cx);
        assert!(!host.occupied() && !flat.active());
        assert!(flat.applying() && editing.busy() && input.is_blocked());
        assert_eq!(editing.accepted().project, before.project);

        app.run_until(WAIT, |_| !flat.applying());
        assert!(!editing.busy() && !input.is_blocked(), "{}", status.get());
        let accepted = editing.accepted();
        let settings = accepted
            .project
            .input
            .flat_field()
            .expect("accepted correction");
        let prepared = reader.resolve(Some(settings)).unwrap();
        assert_eq!(prepared.prepared().unwrap().field(), &settings.map);
        assert_eq!(settings.reference_name, "bare-light.dng");
        assert_eq!(settings.map.area(), [16, 16, 352, 288]);
        // The bare light brightens to the right in red and blue, darkens in green.
        let left = settings.map.gain([96., 160.]).unwrap();
        let right = settings.map.gain([288., 160.]).unwrap();
        assert!(left.x > right.x && left.y < right.y && left.z > right.z);
        assert!(accepted.project.sources.is_empty());
        assert!(editing.restore(Undo).unwrap().is_some());
        assert_eq!(editing.accepted().project, before.project);
        assert_eq!(editing.label(Undo), None);
        drop(flat);

        // Cancel before the next task's first poll, without retiring Editing or the host.
        let pending = open(app);
        tools.action(Action::Primary, &cx);
        assert!(pending.applying() && editing.busy());
        drop(pending);
        app.run_until(WAIT, |_| !editing.busy() && !input.is_blocked());
        assert_eq!(editing.accepted().project, before.project);
        assert!(editing.restore(Redo).unwrap().is_some());
        assert_eq!(editing.accepted().project, accepted.project);
    });
    loader.close();
}
