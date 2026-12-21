//! Manual roll analysis with the region and fitting services outside the UI.
use super::{Analyze, Inputs, Mode};
use crate::{
    application::test_support::{TestApplication, with_application},
    canvas::Canvas,
    editor::{
        Activities, Document, GpuHandles,
        canvas::{self, preview::Display},
        context::Context,
        correction,
        dialogs::Dialogs,
        editing::session::Editing,
        history::Direction::{Redo, Undo},
        kittest_tests::offscreen_renderer,
        photo_analysis,
        source_sampling::SamplingInputs,
        spatial,
        status::Status,
        tests::fixture_gpu,
        tool::{Action, Tool, ToolHost},
        ui::test_support::pointer,
        viewer::Viewer,
        workspace_input::WorkspaceInput,
    },
    grade::GradeSettings,
    photographic::stages::look::Looks,
    project::{AdjustmentLayers, SourceId},
    rendering::{OutputTarget, preview::PreviewRenderer},
    scan_regions::Areas,
    source::{SourceCache, SourceLoader, SourceProvider},
};
use egui_kittest::TestRenderer;
use std::{cell::RefCell, path::PathBuf, sync::Arc, time::Duration};

const WAIT: Duration = Duration::from_secs(30);

fn browse(
    app: &mut TestApplication<'_, ()>,
    viewer: &mut Viewer,
    photos: &Arc<dyn SourceProvider>,
    id: SourceId,
) {
    viewer
        .select(
            id,
            Some(photos.clone()),
            &app.access().executor(),
            |result| {
                result.unwrap();
                None
            },
            |_, _| {},
        )
        .unwrap();
    app.run_until(WAIT, |_| {
        !viewer.loading() && !viewer.preview().preparing_proxy()
    });
}

#[test]
fn one_manual_picture_area_survives_browsing_and_fits_the_roll_in_one_edit() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw");
    let mut document = Document::default();
    document
        .import(&[root.join("roll-0.dng"), root.join("roll-1.dng")])
        .unwrap();
    for (photo, exposure) in document.project.sources.iter_mut().zip([1.25, -0.5]) {
        let grade = GradeSettings {
            exposure,
            ..Default::default()
        };
        photo.adjustment_layers = Some(AdjustmentLayers::with_global(grade).unwrap());
    }
    let samples = SamplingInputs::for_document(&document);
    let editing = Editing::new(document).unwrap();
    let before = editing.accepted();
    let first = before.project.sources[0].id;
    let second = before.project.sources[1].id;
    assert!(!before.project.input.ready());

    let loader = SourceLoader::new();
    let backend = loader.provider(None);
    let cache = Arc::new(SourceCache::new(0));
    let photos = cache.provider(backend.clone());
    let spatial = spatial::Service::new(&editing, cache, samples.access());
    let photo_analysis = photo_analysis::Analysis::default();
    let correction = correction::State::default();
    let (device, queue) = fixture_gpu();
    let evaluation = crate::evaluation::Context::new(device, Default::default());
    let renderer = PreviewRenderer::new(
        evaluation.clone(),
        queue.clone(),
        Arc::new(Looks::new(device)),
    );
    let inputs = Inputs {
        regions: spatial.handle(Some(backend)),
        photo_analysis: photo_analysis.access(),
        correction: correction.handle(Some(renderer.corrections().clone())),
        sources: Some(photos.clone()),
        sampling_inputs: samples.access(),
        gpu: Some(GpuHandles {
            evaluation,
            queue: queue.clone(),
        }),
    };
    let display = Display::new(renderer);
    let mut viewer = Viewer::new(editing.reader(), display.photo_preview());
    let host = ToolHost::<dyn Tool>::default();
    let tools = host.handle();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input.clone());
    let status = Status::default();

    with_application((), |app| {
        let executor = app.access().executor();
        let cx = Context::new(executor.clone(), &activities, &dialogs, &status);
        browse(app, &mut viewer, &photos, first);
        let analyze = Analyze::new(viewer.handle(), editing.writer(), host.handle());
        assert!(matches!(
            analyze.start(Mode::Manual, inputs, &cx, |_| {}),
            Some(super::Event::Started)
        ));
        app.run_until(WAIT, |_| {
            !analyze.is_active() || tools.presentation().unwrap().guidance.is_some()
        });
        assert!(analyze.is_active(), "{}", status.get());
        let metadata = spatial.ready();
        assert!(metadata.matches_inputs(&before.project, &before.spatial_inputs()));
        let initial = tools.presentation().unwrap();
        assert!(!initial.actions.primary().unwrap().enabled);
        assert!(initial.warning.is_some());
        assert!(tools.roll_preview().outlines.is_empty());

        let ctx = egui::Context::default();
        let offscreen = RefCell::new(offscreen_renderer(device, queue));
        let current = viewer.handle();
        let paint = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640., 560.),
                )),
                events,
                ..Default::default()
            };
            let mut layout = None;
            let mut frame = canvas::Frame::default();
            let mut output = ctx.run_ui(input, |ui| {
                let (_, response) =
                    ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                let mut canvas = Canvas::new(ui, &response, None);
                let output = display.output(OutputTarget::Srgb, false, executor.clone());
                let target = canvas::Target::new(output, &mut frame);
                layout = tools.canvas(&mut canvas, target, &cx);
            });
            let mut offscreen = offscreen.borrow_mut();
            offscreen.handle_delta(&mut output.textures_delta);
            let painted = frame.displayed?;
            assert!(painted.view().capture().is_inspection());
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|s| matches!(s.shape, egui::Shape::Callback(_)))
            );
            offscreen.render(&ctx, &output).unwrap();
            let camera = current.loaded().unwrap().developed;
            layout.filter(|_| painted.view().matches_camera(&camera))
        };
        app.run_until(WAIT, |_| paint(vec![]).is_some());
        let layout = paint(vec![]).unwrap();
        // The picture ramp occupies (96, 96, 320, 320) in both authored scans.
        let start = layout.screen_point(egui::pos2(96.5, 96.5));
        let end = layout.screen_point(egui::pos2(415.5, 415.5));
        paint(pointer(start, true)).unwrap();
        paint(vec![egui::Event::PointerMoved(end)]).unwrap();
        paint(pointer(end, false)).unwrap();
        let outlines = tools.roll_preview().outlines;
        assert_eq!(outlines.len(), 2);
        for id in [first, second] {
            let (_, quad) = outlines.iter().find(|(source, _)| *source == id).unwrap();
            let area = Areas::coverage(*quad).unwrap();
            assert_eq!(
                area.exact_rectangle(layout.composition.area()),
                Some([96, 96, 320, 320].into())
            );
        }

        let zoomed = paint(vec![
            egui::Event::PointerMoved(layout.canvas.center()),
            egui::Event::Zoom(2.),
        ])
        .unwrap();
        assert!(zoomed.scale > layout.scale);
        let departure = viewer.lifetime();
        browse(app, &mut viewer, &photos, second);
        assert!(departure.upgrade().is_none());
        app.run_until(WAIT, |_| paint(vec![]).is_some());
        let next = paint(vec![]).unwrap();
        assert_eq!(next.image, layout.image, "the second scan opens at Fit");
        let preview = tools.roll_preview();
        assert_eq!(preview.outlines, outlines);
        assert_eq!(preview.images.sources, [first, second]);
        let actions = tools.presentation().unwrap().actions;
        assert!(actions.primary().unwrap().enabled);
        assert_eq!(editing.accepted().project, before.project);
        tools.action(Action::Primary, &cx);
        assert!(input.is_blocked());
        assert_eq!(editing.accepted().project, before.project);

        app.run_until(WAIT, |_| !analyze.is_active());
        assert!(!host.occupied() && !input.is_blocked());
        assert_eq!(viewer.id(), Some(second));
        let accepted = editing.accepted();
        assert!(accepted.project.input.ready(), "{}", status.get());
        assert_ne!(
            accepted.project.input.film_baseline(),
            before.project.input.film_baseline()
        );
        for id in [first, second] {
            let photo = accepted.project.source(id).unwrap();
            assert!(
                photo
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .is_default_global()
            );
        }
        assert!(editing.restore(Undo).unwrap().is_some());
        assert_eq!(editing.accepted().project, before.project);
        assert_eq!(editing.label(Undo), None);
        assert!(editing.restore(Redo).unwrap().is_some());
        assert_eq!(editing.accepted().project, accepted.project);
    });
    loader.close();
}
