use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    frame_raster::FrameRaster,
    geometry::TextureMapping,
    photographic::stages::interpretation::InspectionView,
    rendering::preview::PhotographRequest,
    scan_regions::PictureGeometry,
};

#[test]
fn photo_framing_errors_are_visible_only_until_the_tool_supplies_its_own_layout() {
    use crate::editor::tests::{add_ready_fixture, fixture, paused_reference_fixture, ui_labels};

    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let id = editor.document.view().id().unwrap();
    let reference = editor.document.view().loaded().unwrap();
    let mut crop = Crop::from_region(reference.area());
    crop.center = [-500., -500.];
    editor
        .document
        .fixture()
        .project
        .photo_mut(id)
        .unwrap()
        .crop = Some(crop);
    let error = editor
        .document
        .view()
        .drawable_composition()
        .unwrap_err()
        .to_string();

    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let context = egui::Context::default();
            let paint = |editor: &mut Editor| {
                let mut output = context.run_ui(Default::default(), |ui| {
                    editor.show_canvas(ui, None, cx);
                });
                output.textures_delta.clear();
                ui_labels(output).iter().any(|(label, _)| label == &error)
            };

            editor.install_flat_fixture(None, None);
            assert!(paint(editor));
            assert!(editor.canvas_layout().is_none());

            paused_reference_fixture(editor, reference, None);
            assert!(!paint(editor));
            assert!(editor.canvas_layout().is_some());
        });
    });
}

#[test]
fn z_fits_without_text_focus_but_does_not_intercept_numeric_text() {
    use crate::editor::tests::{add_ready_fixture, app_frame, fixture, paint_controller};

    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let context = egui::Context::default();
    editor.document.view().viewport_mut().zoom = Some(1.);
    with_application(editor, |app| {
        app_frame(app, &context, vec![]);
        let key = |pressed| egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        app_frame(app, &context, vec![key(true), key(false)]);
        app.read(|editor| assert!(editor.document.view().viewport().zoom.is_none()));

        let focus = egui::Id::new("numeric");
        context.memory_mut(|memory| memory.request_focus(focus));
        let mut text = String::new();
        let mut output = context.run_ui(
            egui::RawInput {
                events: vec![key(true), egui::Event::Text("z".into()), key(false)],
                ..Default::default()
            },
            |ui| {
                ui.add(egui::TextEdit::singleline(&mut text).id(focus));
                paint_controller(app, ui);
            },
        );
        output.textures_delta.clear();
        app.read(|editor| assert!(editor.document.view().viewport().zoom.is_none()));
        assert_eq!(text, "z");
    });
}

pub(super) fn set_fixture_correction(
    editor: &mut Editor,
    settings: Option<crate::flat_field::FlatFieldSettings>,
) {
    let mut fixture = editor.document.fixture();
    *fixture.project.input.flat_field_mut().unwrap() = settings;
}

pub(super) fn pending_correction(
    editor: &mut Editor,
    pixels: &impl crate::source_recipe::SourcePixels,
) -> correction::Resources {
    let area: crate::geometry::SourceRegion = pixels.source_key().info().area.into();
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![glam::DVec3::new(1.4, 0.7, 1.2); 4],
        )
        .unwrap(),
    );
    let settings = crate::flat_field::FlatFieldSettings::new("reference.dng", map);
    set_fixture_correction(editor, Some(settings));
    let resources = editor.correction();
    assert!(resources.pending());

    resources
}

fn mapping(app: &TestApplication<'_, Editor>) -> Option<(TextureMapping, FrameRaster, bool)> {
    let context = egui::Context::default();
    let mut result = None;
    let mut output =
        context.run_ui(Default::default(), |ui| {
            app.enter(|editor, cx| {
                let ready = editor.document.view().loaded().unwrap();
                let composition = editor.document.view().framing(ready.area()).unwrap();
                let size = composition.size();
                let canvas = egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0] as f32, size[1] as f32),
                );
                let geometry = editor.document.view().viewport_mut().layout_composition(
                    canvas,
                    composition,
                    1.,
                );

                let response = ui.allocate_rect(canvas, egui::Sense::hover());
                let mut canvas = Canvas::new(
                    ui,
                    &response,
                    None,
                    editor.display.destination(editor.document.target()),
                );
                let image = editor.document.view().handle().paint(
                    &mut canvas,
                    geometry.view(),
                    &cx.executor(),
                );
                let Some(paint) = image.displayed else {
                    return;
                };
                result = Some((
                    paint.mapping(),
                    paint.view().frame(),
                    editor.document.view().preview().working.displayed.is_some(),
                ));
            });
        });
    output.textures_delta.clear();
    result
}

#[test]
fn the_working_view_follows_the_inspection_toggle() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(glam::DVec3::splat(0.9)));
    let context = egui::Context::default();
    with_application(editor, |app| {
        for source in [false, true, false] {
            app.update(|editor| editor.document.view().set_source(source));
            for _ in 0..3 {
                crate::editor::tests::app_frame(app, &context, vec![]);
            }
            app.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .view()
                        .preview()
                        .working
                        .capture()
                        .unwrap()
                        .is_inspection(),
                    source
                );
            });
        }
    });
}

#[test]
fn an_uninitialized_viewer_does_not_paint_through_an_alternate_proxy_renderer() {
    use crate::editor::tests::UiFixture;

    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::add_ready_fixture(&mut editor);
    editor.document.view().preview_mut().working = WorkingView::default();
    editor.document.view().set_source(true);
    editor.scopes.visible = false;
    let context = egui::Context::default();
    ui::configure_fonts(&context);
    for _ in 0..3 {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 800.),
                )),
                ..Default::default()
            },
            |ui| editor.ui(ui),
        );
        output.textures_delta.clear();
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
            "an unavailable shared renderer must not silently select a second image-processing path"
        );
    }
}

#[test]
fn source_inspection_uses_acquired_pixels_while_the_cached_proxy_is_still_selected() {
    let editor = super::super::tests::authored_fixture(&["patches.dng"]);
    editor.document.view().set_source(false);
    editor.document.view().set_source_exposure(0.75);
    editor
        .document
        .view()
        .set_source_white_balance(crate::raw::SourceWhiteBalance::AsShot);
    let expected = PhotographRequest::inspection(editor.source_parameters(0.75).unwrap()).unwrap();
    let ready = editor.document.view().take_loaded().unwrap();
    let area = ready.area();
    editor.use_test_thumbnails(None);
    editor.thumbnail_images_mut().seed(
        ready.key.info(),
        ready.key.file().clone(),
        Arc::new(crate::editor::tests::camera_proxy(&ready.capture)),
    );
    editor.document.view().restore_cached();
    let context = egui::Context::default();
    let source = ready.capture.clone();
    with_application(editor, |app| {
        let paint_sample = || {
            let mut output = context.run_ui(Default::default(), |ui| {
                app.enter(|editor, cx| {
                    let composition = editor
                        .document
                        .view()
                        .drawable_composition()
                        .unwrap()
                        .unwrap();
                    assert_eq!(composition.area(), area);
                    let canvas =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.));
                    let layout = editor.document.view().viewport_mut().layout_composition(
                        canvas,
                        composition,
                        1.,
                    );

                    let response = ui.allocate_rect(canvas, egui::Sense::hover());
                    let viewer = editor.document.view().handle();
                    let image = viewer.paint_source(
                        &mut Canvas::new(
                            ui,
                            &response,
                            None,
                            editor.display.destination(editor.document.target()),
                        ),
                        layout.view(),
                        &cx.executor(),
                    );
                    editor.document.viewer.visit.canvas_frame.image = image;
                });
            });
            output.textures_delta.clear();
        };
        paint_sample();
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .view()
                    .preview()
                    .working
                    .requested_capture()
                    .is_none()
            )
        });

        app.update(|editor| editor.document.view().set_loaded(Some(ready)));
        paint_sample();
        app.read(|editor| {
            assert!(editor.document.view().pending_proxy().is_some());
            let request = editor
                .document
                .viewer
                .visit
                .canvas_frame
                .image
                .requested
                .as_ref()
                .unwrap();
            assert!(request.capture() == &expected);
            assert!(!request.is_proxy());
            let working = &editor.document.view().preview().working;
            assert!(Arc::ptr_eq(
                working.requested_capture().unwrap().inputs().first(),
                source.inputs().first()
            ));
            assert!(working.capture().unwrap() == &expected);
            assert!(!editor.document.view().showing_source());
        });
    });
}

#[test]
fn uncropped_view_uses_physical_detail_and_keeps_fit_aligned_under_a_turned_draft() {
    let area = crate::geometry::SourceRegion {
        x: 7,
        y: 11,
        width: 6000,
        height: 4000,
    };
    let mut turned = Orientation::default();
    turned.turn_clockwise();
    turned.flip_horizontal = true;
    let composition = Composition::new(area, Default::default(), turned).unwrap();
    let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 1200.));
    let crop = Crop {
        center: [3107., 1911.],
        size: [800, 600],
        angle: 0.19,
    };
    let mut viewport = Viewport::default();
    viewport.zoom = Some(1.);
    let layout = viewport.layout_crop(canvas, composition.cropped(crop).unwrap(), 2.);
    let view = layout.uncropped_view();
    let (detail, fit, draw) = view.working_rasters(2.).unwrap();
    assert_eq!(draw, canvas);
    assert_eq!(fit, [1600, 2400]);
    assert_eq!(detail.composition, composition);
    let mut whole = FrameRaster::full(composition).unwrap();
    whole.output = fit;
    for axis in 0..2 {
        let span = detail.max.0[axis] - detail.min.0[axis];
        assert!((span - f64::from(detail.output[axis])).abs() <= 0.5);
        assert!(span < whole.max.0[axis]);
    }
    let (s, c) = crop.angle.sin_cos();
    for frame in [detail, whole] {
        let uv = view.mapping(draw, frame);
        for [u, v] in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]] {
            let xy = std::array::from_fn(|i| {
                let t = uv.origin[i] + u * uv.x_axis[i] + v * uv.y_axis[i];
                assert!((-1e-6..=1.000001).contains(&t));
                f64::from(t) * f64::from(frame.output[i])
            });
            let actual = frame.source_point(xy).0;
            // Clockwise quarter turn followed by horizontal reflection swaps axes.
            let dx = f64::from(v - 0.5) * 2400.;
            let dy = f64::from(u - 0.5) * 1800.;
            assert!((actual[0] - (crop.center[0] + c * dx - s * dy)).abs() < 0.001);
            assert!((actual[1] - (crop.center[1] + s * dx + c * dy)).abs() < 0.001);
        }
    }
}

fn assert_source_corners(uv: TextureMapping, frame: FrameRaster, crop: Crop) {
    let (s, c) = crop.angle.sin_cos();
    for corner in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]] {
        let texture: [f64; 2] = std::array::from_fn(|axis| {
            f64::from(uv.origin[axis])
                + corner[0] * f64::from(uv.x_axis[axis])
                + corner[1] * f64::from(uv.y_axis[axis])
        });
        let actual = frame
            .source_point(std::array::from_fn(|axis| {
                texture[axis] * f64::from(frame.output[axis])
            }))
            .0;
        // Independent accepted-crop reference, not the composition/UV helper under test.
        let x = (corner[0] - 0.5) * f64::from(crop.size[0]);
        let y = (corner[1] - 0.5) * f64::from(crop.size[1]);
        let expected = [
            crop.center[0] + c * x - s * y,
            crop.center[1] + s * x + c * y,
        ];
        for axis in 0..2 {
            assert!(
                (actual[axis] - expected[axis]).abs() < 0.0002,
                "preview must show the accepted source crop: corner={corner:?}, actual={actual:?}, expected={expected:?}"
            );
        }
    }
}

fn provisional_then_physical(app: &mut TestApplication<'_, Editor>) {
    app.run_until(std::time::Duration::from_secs(20), |editor| {
        !editor.document.view().preview().preparing_proxy()
    });
    let crop = app.read(|editor| {
        editor.document.view().supply_camera_proxy();
        editor.photo_crop().unwrap()
    });
    let admission = crate::background::testing::pause();
    let (uv, frame, physical) = mapping(app).unwrap_or_else(|| {
        app.run_until(Duration::from_secs(20), |editor| {
            !editor.document.view().preview().fallback.pending()
        });
        mapping(app).expect("the proxy paints independently of physical acquisition")
    });
    assert!(
        !physical,
        "exercise the provisional renderer before original acquisition"
    );
    assert_source_corners(uv, frame, crop);
    app.pump();
    assert!(app.read(|editor| editor.document.view().preview().working.preparing()));
    drop(admission);
    app.run_until(Duration::from_secs(20), |editor| {
        editor.document.view().preview().working.support_ready()
    });
    let (uv, frame, physical) = mapping(app).unwrap();
    assert!(
        physical,
        "compare the accepted original-derived working view too"
    );
    assert_source_corners(uv, frame, crop);
}

#[test]
fn proxy_and_working_image_keep_the_same_crop_after_apply_and_source_revisit() {
    for (angle, inspection) in [(0., true), (2.5, true), (0., false), (2.5, false)] {
        let mut editor = super::super::tests::authored_fixture(&["roll-0.dng", "roll-1.dng"]);
        editor.set_dmin(Some(DVec3::splat(3000. / 4031.)));
        editor.document.view().set_source(inspection);

        // Declared frame measurements isolate the displayed geometry from detector discovery.
        let geometry = PictureGeometry {
            size: [496, 496],
            angle,
            sides: [112., 368., 104., 296.].map(Some),
        };
        let document = editor.document.accepted();
        let metadata = auto_crop::declared_picture_regions(&document, &geometry);
        let (reply, receive) = futures_channel::oneshot::channel();
        editor.document.spatial.set_reply(receive);
        let first = document.project.photos[0].id;
        let second = document.project.photos[1].id;
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                auto_crop::start_review(
                    editor,
                    document.project.photo_ids().collect::<Vec<_>>(),
                    cx,
                )
            });
            reply.send(Ok(Some(metadata))).unwrap();
            app.run_until(Duration::from_secs(20), |editor| {
                editor.document.auto_crop.reviewing()
            });
            app.update(|editor| {
                editor.adjust_auto_crop_margin(0.);
                assert!(editor.auto_crop_valid());
                editor.finish_auto_crop(true);
            });
            app.run_until(Duration::from_secs(20), |editor| {
                !editor.document.auto_crop.reviewing()
            });
            app.read(|editor| assert!(editor.photo_crop().is_some()));
            provisional_then_physical(app);
            app.enter(|editor, cx| editor.browse_photo(second, cx));
            app.run_until(Duration::from_secs(20), |editor| {
                !editor.interaction_blocked() && !editor.document.view().loading()
            });
            app.enter(|editor, cx| editor.browse_photo(first, cx));
            app.run_until(Duration::from_secs(20), |editor| {
                !editor.interaction_blocked() && !editor.document.view().loading()
            });
            provisional_then_physical(app);
        });
    }
}

fn hold_proxy(
    editor: &mut Editor,

    cx: &UiContext<'_, Editor>,
    target: OutputTarget,
) -> fallback::HeldDelivery {
    editor.document.view().supply_camera_proxy();
    let proxy = editor
        .document
        .view()
        .preview()
        .developed_proxy()
        .cloned()
        .unwrap();
    let frame = preview_frame(editor.canvas_layout().unwrap().0.composition, proxy.size()).unwrap();
    let capture = PhotographRequest::Inspection(
        InspectionView::new(glam::DMat3::IDENTITY, 0.).unwrap(),
        None,
    );
    let renderer = editor.document.view().preview().working.renderer.clone();
    let preview = &mut editor.document.view().preview_mut().fallback;
    let held = preview.hold_next_delivery();
    let demand = fallback::Demand {
        proxy,
        frame,
        capture,
        target,
    };
    assert!(
        preview
            .request_frame(demand, renderer, &cx.executor())
            .is_none()
    );
    assert!(preview.pending());
    held
}

#[test]
fn panicking_proxy_production_settles_without_a_paint_or_a_frame() {
    let (editor, _, _) = pollster::block_on(crate::editor::processing::tests::fixture());
    with_application(editor, |app| {
        let held = app.enter(|editor, cx| hold_proxy(editor, cx, OutputTarget::Srgb));
        app.run_until(Duration::from_secs(15), |_| held.produced());
        assert!(held.panic_on_release());
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().fallback.error().is_some()
        });
        app.read(|e| {
            let preview = &e.document.view().preview().fallback;
            assert!(matches!(preview.error(), Some(Error::Gpu(_))));
            assert!(!preview.pending() && preview.rendered().is_none());
        });
    });
}

#[test]
fn a_last_surface_can_consume_its_proxy_after_another_surface_draws_first() {
    let (editor, _, _) = pollster::block_on(crate::editor::processing::tests::fixture());
    with_application(editor, |app| {
        let last = app.enter(|editor, cx| {
            let viewer = editor.document.view();
            viewer.preview_mut().fallback.begin_canvas(1);
            viewer.preview_mut().fallback.retire_current();
            viewer.preview_mut().fallback.begin_canvas(1);
            hold_proxy(editor, cx, OutputTarget::DisplayP3)
        });
        app.run_until(Duration::from_secs(15), |_| last.produced());
        assert!(last.release());
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().fallback.rendered().is_some()
        });
        app.enter(|editor, cx| {
            let mut view = editor.document.view().preview_mut();
            let renderer = view.renderer();
            let preview = &mut view.fallback;
            let demand = preview.demand().unwrap().clone();
            let delivered = preview.rendered().unwrap().clone();
            preview.begin_canvas(2);
            preview.retire_current(); // The first surface already has its working view.
            preview.begin_canvas(2);
            let painted = preview
                .request_frame(demand, renderer, &cx.executor())
                .unwrap();
            assert!(Arc::ptr_eq(&delivered, &painted));
        });
    });
}

#[test]
fn replaced_proxy_cannot_publish_into_a_new_request_for_the_same_capture() {
    let (editor, _, _) = pollster::block_on(crate::editor::processing::tests::fixture());
    let request =
        |editor: &mut Editor, cx: &UiContext<'_, Editor>, target| hold_proxy(editor, cx, target);

    with_application(editor, |app| {
        let departed = app.enter(|editor, cx| request(editor, cx, OutputTarget::Srgb));
        app.run_until(Duration::from_secs(15), |_| departed.produced());
        let (queued, current) = app.enter(|editor, cx| {
            let queued = request(editor, cx, OutputTarget::DisplayP3);
            let current = request(editor, cx, OutputTarget::Srgb);
            (queued, current)
        });
        app.run_until(Duration::from_secs(15), |_| current.produced());

        assert!(
            !queued.release(),
            "a request replaced before the executor runs must lose delivery"
        );
        assert!(
            !departed.release(),
            "a retired producer must lose its continuation"
        );
        app.read(|editor| {
            let preview = &editor.document.view().preview().fallback;
            assert!(preview.pending() && preview.rendered().is_none());
        });

        assert!(current.release());
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().fallback.rendered().is_some()
        });
        app.read(|editor| {
            let preview = editor.document.view().preview();
            let frame = preview.fallback.rendered().unwrap();
            assert!(frame.capture().is_inspection());
            assert_eq!(frame.target(), OutputTarget::Srgb);
        });
    });
}

#[test]
fn rapid_proxy_edits_wait_for_one_submission_then_render_the_latest() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Only this test advances the submission callbacks on the proxy's device.
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let renderer = Editor::new(&device, &queue)
        .display
        .renderer
        .clone()
        .unwrap();
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let photo = editor.document.view().loaded().unwrap();
    let proxy = crate::editor::tests::fixture_proxy(
        &renderer,
        Arc::new(crate::editor::tests::camera_proxy(&photo.capture)),
        &photo.key,
    );
    let composition =
        crate::geometry::Composition::new(photo.area(), Default::default(), Default::default())
            .unwrap();
    let frame = preview_frame(composition, proxy.size()).unwrap();
    let demand = |ev| fallback::Demand {
        proxy: proxy.clone(),
        frame,
        capture: PhotographRequest::Inspection(
            InspectionView::new(glam::DMat3::IDENTITY, ev).unwrap(),
            None,
        ),
        target: OutputTarget::Srgb,
    };
    with_application(fallback::Preview::default(), |app| {
        let request =
            |preview: &mut fallback::Preview, cx: &UiContext<'_, fallback::Preview>, pass, ev| {
                preview.begin_canvas(pass);
                preview.request_frame(demand(ev), Some(renderer.clone()), &cx.executor())
            };
        app.enter(|preview, cx| request(preview, cx, 1, 0.));
        app.run_until(Duration::from_secs(15), |preview| {
            preview.rendered().is_some()
        });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();

        let count = Arc::new(AtomicUsize::new(0));
        let submissions = count.clone();
        let _watch = queue.observe_submissions(move || {
            submissions.fetch_add(1, Ordering::Relaxed);
        });
        let first = app
            .enter(|preview, cx| request(preview, cx, 2, 0.25))
            .unwrap();
        assert!(first.in_flight());
        let one_edit = count.swap(0, Ordering::Relaxed);
        assert!(one_edit > 0);
        for i in 1..=16 {
            app.enter(|preview, cx| {
                assert!(request(preview, cx, 2 + i, i as f64 / 16. + 0.25).is_none());
            });
            app.pump();
            assert_eq!(count.load(Ordering::Relaxed), 0);
        }
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        app.run_until(Duration::from_secs(15), |preview| {
            preview.rendered().is_some()
        });
        app.read(|preview| {
            assert!(
                preview
                    .rendered()
                    .unwrap()
                    .matches_photograph(&demand(1.25).capture)
            )
        });
        assert_eq!(count.load(Ordering::Relaxed), one_edit);
    });
}

#[test]
fn same_proxy_inspection_reuses_unchanged_correction_but_refreshes_changed_project_gains() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let preview = editor.display.renderer.as_ref().unwrap();
    let device = preview.evaluation().device().clone();
    let queue = preview.queue().clone();
    let photo = editor.document.view().loaded().unwrap();
    let proxy = crate::editor::tests::fixture_proxy(
        preview,
        Arc::new(crate::editor::tests::camera_proxy(&photo.capture)),
        &photo.key,
    );

    let layout = editor.document.view().viewport_mut().layout(
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.)),
        photo.area(),
        1.,
    );
    editor
        .document
        .view()
        .preview_mut()
        .set_proxy(proxy.clone());
    let context = egui::Context::default();
    with_application((), |app| {
        let cx = app.access();
        let capture = PhotographRequest::Inspection(
            InspectionView::new(glam::DMat3::IDENTITY, 0.).unwrap(),
            None,
        );

        let mut paint = |editor: &mut Editor, capture: &PhotographRequest| {
            let target = editor.preview_target();
            let draw = || {
                editor.document.view().preview_mut().preview_paint(
                    fallback::Demand {
                        proxy: proxy.clone(),
                        frame: preview_frame(layout.composition, proxy.size()).unwrap(),
                        capture: capture.clone(),
                        target,
                    },
                    layout.view(),
                    layout.view().visible(),
                    &context,
                    &cx.executor(),
                )
            };
            if draw().is_none() {
                app.run_until(Duration::from_secs(15), |_| {
                    !editor.document.view().preview().fallback.pending()
                });
                draw().expect("the compiled inspection is drawable");
            }
        };
        paint(&mut editor, &capture);
        let original = editor
            .document
            .view()
            .preview()
            .fallback
            .rendered()
            .unwrap()
            .clone();
        let original_pixels = crate::preview_readback::frame_pixels(&device, &queue, &original);
        paint(&mut editor, &capture);
        assert!(
            Arc::ptr_eq(
                &original,
                editor
                    .document
                    .view()
                    .preview()
                    .fallback
                    .rendered()
                    .unwrap()
            ),
            "unchanged inspection must reuse the current rendered value"
        );

        let id = editor.document.view().id().unwrap();
        let document = editor.document.accepted();
        let photo = document.project.photo(id).unwrap();
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                document.fixture_area(photo.id),
                [2, 2],
                vec![glam::DVec3::new(0.8, 1.1, 1.2); 4],
            )
            .unwrap(),
        );
        let settings =
            crate::flat_field::FlatFieldSettings::new(photo.source.file_name().unwrap(), map);
        set_fixture_correction(&mut editor, Some(settings));
        pollster::block_on(editor.correction().wait_until_ready()).unwrap();
        let corrected_capture = capture
            .clone()
            .with_inspection_correction(editor.correction().map().cloned());

        paint(&mut editor, &corrected_capture);
        let corrected = editor
            .document
            .view()
            .preview()
            .fallback
            .rendered()
            .unwrap()
            .clone();
        assert!(!Arc::ptr_eq(&original, &corrected));
        let corrected_pixels = crate::preview_readback::frame_pixels(&device, &queue, &corrected);
        assert_eq!(original_pixels.len(), corrected_pixels.len());
        assert!(
            original_pixels
                .iter()
                .zip(&corrected_pixels)
                .any(|(a, b)| (0..3).any(|channel| (a[channel] - b[channel]).abs() > 1e-4)),
            "a correction edit must refresh pixels even when proxy, inspection transform and geometry stay the same"
        );
        assert_eq!(
            original_pixels,
            crate::preview_readback::frame_pixels(&device, &queue, &original),
            "the prior rendered value remains valid for its held consumer"
        );
        paint(&mut editor, &corrected_capture);
        assert!(Arc::ptr_eq(
            &corrected,
            editor
                .document
                .view()
                .preview()
                .fallback
                .rendered()
                .unwrap()
        ));

        set_fixture_correction(&mut editor, None);
        editor
            .document
            .correction
            .publisher()
            .publish(Default::default());

        paint(&mut editor, &capture);
        let cleared = editor
            .document
            .view()
            .preview()
            .fallback
            .rendered()
            .unwrap()
            .clone();
        assert_eq!(
            original_pixels,
            crate::preview_readback::frame_pixels(&device, &queue, &cleared)
        );
        assert!(proxy.same_source(editor.document.view().preview().developed_proxy().unwrap()));
    });
}
