use super::*;
use crate::{
    application::test_support::with_application,
    canvas::Zoom,
    editor::tests::{captured_fixture, fixture_gpu, fixture_proxy},
    exposure_reference::ReferenceExposure,
    photographic::stages::look::Looks,
    processing::InputSettings,
    project::{Photo, Project},
    scan::LoadedCapture,
    viewport::Viewport,
};
use egui_kittest::TestRenderer;
use std::time::Duration;

fn prepare(preview: &mut PhotoPreview, source: Arc<LoadedSource>, executor: &Executor<'_>) {
    let renderer = preview.renderer().unwrap();
    preview.prepare_proxy(
        async move {
            let pixels = crate::editor::tests::camera_proxy(&source);
            Ok(Some(fixture_proxy(
                &renderer,
                Arc::new(pixels),
                source.key(),
            )))
        },
        executor,
    );
}

fn display() -> Display {
    let (device, queue) = fixture_gpu();
    Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ))
}

#[test]
fn two_photographs_share_a_display_but_move_and_zoom_independently() {
    let display = display();
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Project::default()
    };
    let photos = [8000, 32000].map(|level| {
        let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [level; 3]);
        let source = LoadedCapture::open(file.path()).unwrap();
        let id = project
            .add_photo(Photo::from_capture(file.path().into()))
            .unwrap();
        let recipe = project
            .image_recipe_for_capture(id, &source, Some(ReferenceExposure::Recorded(0.)))
            .unwrap();
        (
            LoadedSource::capture(source),
            recipe.composition,
            PhotographRequest::Recipe(Arc::new(recipe)),
        )
    });
    let context = egui::Context::default();
    let (device, queue) = fixture_gpu();
    let mut renderer = crate::editor::kittest_tests::offscreen_renderer(device, queue);
    let mut previews = photos.each_ref().map(|_| display.photo_preview());
    let mut viewports = [Viewport::default(); 2];
    with_application((), |app| {
        let executor = app.access().executor();
        for (preview, (source, _, _)) in previews.iter_mut().zip(&photos) {
            prepare(preview, source.clone(), &executor);
        }
        app.run_until(Duration::from_secs(15), |_| {
            previews.iter().all(|p| !p.preparing_proxy())
        });
        let mut paint = |previews: &mut [PhotoPreview; 2], zoom| {
            let mut frames = Vec::new();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(128., 64.),
                )),
                ..Default::default()
            };
            let mut output = context.run_ui(input, |ui| {
                ui.horizontal(|ui| {
                    for (i, preview) in previews.iter_mut().enumerate() {
                        let (source, composition, capture) = &photos[i];
                        let (_, response) = ui.allocate_exact_size(
                            egui::vec2(40., 40.),
                            egui::Sense::click_and_drag(),
                        );
                        let mut canvas = Canvas::new(
                            ui,
                            &response,
                            if i == 0 { zoom } else { None },
                            OutputTarget::Srgb,
                        );
                        let layout = canvas.layout(&mut viewports[i], *composition);
                        let (layout, _) = canvas.navigate(&mut viewports[i], layout);
                        let image = preview
                            .image(
                                &canvas,
                                layout.view(),
                                Pixels {
                                    native: Some(source),
                                    cached: None,
                                },
                                capture.clone(),
                                &executor,
                            )
                            .unwrap();
                        let requested = image.requested.unwrap();
                        assert!(
                            !requested.is_proxy(),
                            "a fallback draw still requests originals"
                        );
                        assert!(requested.capture() == capture);
                        let Some(drawable) = image.drawable else {
                            continue;
                        };
                        let painted = drawable
                            .paint(&canvas, None)
                            .expect("each surface submitted a frame");
                        assert!(painted.view().matches_photograph(capture));
                        frames.push(painted);
                    }
                });
            });
            renderer.handle_delta(&mut output.textures_delta);
            let clips: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| {
                    matches!(shape.shape, egui::Shape::Callback(_)).then_some(shape.clip_rect)
                })
                .collect();
            if frames.len() < 2 {
                return None;
            }
            assert_eq!(clips.len(), 2);
            assert!(clips[0].right() <= clips[1].left());
            let image = renderer.render(&context, &output).unwrap();
            let green = |clip: egui::Rect| {
                let centre = clip.center();
                image.get_pixel(centre.x as u32, centre.y as u32)[1]
            };
            assert!(green(clips[0]) > 0 && green(clips[0]) < green(clips[1]));
            Some(frames)
        };
        let hold = crate::background::testing::pause();
        assert!(paint(&mut previews, None).is_none());
        app.run_until(Duration::from_secs(15), |_| {
            previews.iter().all(|p| !p.fallback.pending())
        });
        let initial = paint(&mut previews, None).unwrap();
        for (preview, frame) in previews.iter().zip(&initial) {
            assert!(Arc::ptr_eq(
                frame.view(),
                preview.fallback.rendered().unwrap()
            ));
        }

        // Move the owners while both physical calculations are pending.
        let mut moved = Box::new(previews);
        drop(hold);
        app.run_until(Duration::from_secs(15), |_| {
            moved.iter().all(|p| p.working.support_ready())
        });
        let fitted = paint(&mut moved, None).unwrap();
        for ((preview, frame), (source, _, _)) in moved.iter().zip(&fitted).zip(&photos) {
            assert!(preview.fallback.rendered().is_none());
            assert!(frame.view().matches_camera(source));
        }

        paint(&mut moved, Some(Zoom::ActualSize)).unwrap();
        app.run_until(Duration::from_secs(15), |_| {
            moved[0].working.support_ready()
        });
        let zoomed = paint(&mut moved, None).unwrap();
        assert!(zoomed[0].view().frame().min.0[0] > fitted[0].view().frame().min.0[0]);
        assert_eq!(zoomed[1].view().frame(), fitted[1].view().frame());
    });
}

#[test]
fn replacing_a_preview_with_a_queued_proxy_failure_leaves_its_sibling_running() {
    let display = display();
    let source = LoadedSource::capture(captured_fixture());
    let mut first = display.photo_preview();
    let mut sibling = first.for_visit();
    let (release, gate) = futures_channel::oneshot::channel();
    first.proxy_gate = Some(gate);
    with_application((), |app| {
        let executor = app.access().executor();
        prepare(&mut first, source.clone(), &executor);
        app.pump();
        prepare(&mut sibling, source, &executor);
        release
            .send(Err(Error::Gpu("retired proxy".into())))
            .unwrap();
        first = first.for_visit();
        app.run_until(Duration::from_secs(15), |_| !sibling.preparing_proxy());
        assert!(sibling.developed_proxy().is_some());
        assert!(first.proxy.is_none());
    });
}
