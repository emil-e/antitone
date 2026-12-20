use super::*;
use crate::preview_readback::image_pixels;

fn positive_capture(editor: &Editor) -> PhotographRequest {
    PhotographRequest::Recipe(Arc::new(editor.document.photograph().unwrap()))
}

fn inspection_capture(editor: &Editor, ev: f64) -> PhotographRequest {
    PhotographRequest::inspection(editor.source_parameters(ev).unwrap()).unwrap()
}

fn preview_image(editor: &Editor, input: &PhotographRequest) -> Arc<DisplayTexture> {
    let view = editor
        .document
        .visit
        .preview
        .fallback
        .rendered()
        .expect("shared provisional renderer");
    assert!(
        view.matches_photograph(input),
        "the displayed frame must match its capture"
    );
    assert_eq!(view.target(), editor.document.target());
    assert_eq!(
        view.frame().composition,
        editor.canvas_frame.layout.unwrap().0.composition
    );
    assert!(
        !view.in_flight(),
        "draw must submit and complete the provisional view"
    );
    view.texture().clone()
}

fn assert_same_pixels(actual: &[[f32; 4]], expected: &[[f32; 4]]) {
    assert_eq!(actual.len(), expected.len());
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        for channel in 0..4 {
            assert!(
                (actual[channel] - expected[channel]).abs() < 3e-5,
                "pixel {index}, channel {channel}: {actual:?} vs {expected:?}"
            );
        }
    }
}

async fn gpu() -> (wgpu::Device, crate::gpu::submission::Queue) {
    let instance = crate::gpu::instance();
    let adapter = instance.request_adapter(&Default::default()).await.unwrap();
    crate::gpu::submission::request_device(&adapter, &Default::default())
        .await
        .unwrap()
}

fn proxy() -> Arc<Proxy> {
    Arc::new(
        Proxy::from_cached(
            [3, 2],
            vec![[8000., 6000., 4000., 0.]; 6],
            glam::DMat3::IDENTITY,
        )
        .unwrap(),
    )
}

fn add_source(editor: &mut Editor, path: PathBuf) -> SourceId {
    std::fs::write(&path, b"cache fixture, not a RAW").unwrap();
    let development = [1.; 4];
    let id = editor
        .document
        .fixture()
        .register_with_development(
            Source {
                starting_ev: None,

                id: SourceId(0),
                path: path.clone(),

                adjustment_layers: Some(crate::project::AdjustmentLayers::with_default_global()),
                repairs: Default::default(),
                orientation: Some(Default::default()),
                crop: None,
            },
            [12, 7, 864, 576],
            development,
        )
        .unwrap();
    editor.document.thumbnails.seed(
        editor
            .document
            .accepted()
            .source_key(id)
            .unwrap()
            .development(),
        FileKey::new(&path),
        proxy(),
    );
    id
}

fn frame(
    editor: &mut Editor,
    context: &egui::Context,
    cx: &UiContext<'_, Editor>,
) -> egui::FullOutput {
    context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            ..Default::default()
        },
        |ui| editor.draw_ui(ui, cx),
    )
}

fn draw(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    context: &egui::Context,
    renderer: &mut egui_wgpu::Renderer,
    mut output: egui::FullOutput,
) {
    for (id, deltas) in &output.textures_delta.set {
        for delta in deltas {
            queue.with_upload_queue(|queue| renderer.update_texture(device, queue, *id, delta));
        }
    }
    output.textures_delta.clear();
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [1100, 800],
        pixels_per_point: 1.,
    };
    let jobs = context.tessellate(output.shapes, output.pixels_per_point);
    let mut encoder = device.create_command_encoder(&Default::default());
    let commands = queue.with_upload_queue(|queue| {
        renderer.update_buffers(device, queue, &mut encoder, &jobs, &screen)
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pending preview offscreen paint"),
        size: wgpu::Extent3d {
            width: 1100,
            height: 800,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), &jobs, &screen);
    }
    queue.submit(commands.into_iter().chain([encoder.finish()]));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

#[test]
fn pending_preview_paints_current_composition_and_geometry_tools_use_metadata_not_preview_pixels() {
    pollster::block_on(async {
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let editor = super::super::tests::fixture();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                let display = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
                editor.initialize_viewer(display.renderer(&queue));
                editor.document.thumbnails =
                    (Thumbnails::with_disk(device.clone(), queue.clone(), display, None))
                        .with_sources(editor.document.cache.clone());
                let path = directory.path().join("selected.ARW");
                let id = add_source(editor, path.clone());
                {
                    let mut document = editor.document.fixture();
                    document.project.input.film_baseline_mut().unwrap().exposure = 1.25;
                    let source = document.project.source_mut(id).unwrap();
                    source.orientation.get_or_insert_default().turn_clockwise();
                    source.crop = Some(Crop::from_region(Rect {
                        x: 120,
                        y: 70,
                        width: 600,
                        height: 400,
                    }));
                    let layers = source.adjustment_layers.as_mut().unwrap();
                    layers
                        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
                        .unwrap();
                }
                let before = editor.document.accepted().project.clone();

                editor.browse_photo(id, cx);
                assert!(editor.document.visit.source.pending());
                assert!(editor.document.visit.source.ready.is_none());
                assert!(editor.document.visit.pending_preview.is_some());
                assert!(!editor.interaction_blocked());
                assert!(editor.scope_input().is_err());

                editor.begin_crop();
                assert!(
                    editor.cropping(),
                    "accepted source geometry is available before its full pixels"
                );
                assert!(editor.document.visit.source.ready.is_none());
                editor.end_tool();
                assert!(!editor.measurement_pending());
                assert!(editor.document.export.operation.is_none());

                let context = egui::Context::default();
                context.enable_accesskit();
                let mut renderer = egui_wgpu::Renderer::new(
                    &device,
                    wgpu::TextureFormat::Rgba16Float,
                    Default::default(),
                );
                let mut saw_preparation = false;
                for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                    editor.document.set_target(target);
                    for source in [false, true] {
                        editor.document.source = source;
                        editor.source_exposure = 2.;
                        let output = frame(editor, &context, cx);
                        saw_preparation |= output
                            .platform_output
                            .accesskit_update
                            .as_ref()
                            .is_some_and(|update| {
                                update.nodes.iter().any(|(_, node)| {
                                    node.role() == egui::accesskit::Role::ProgressIndicator
                                        && node.label() == Some("Preparing photo view")
                                })
                            });
                        assert!(editor.document.visit.source.ready.is_none());
                        assert!(editor.document.visit.pending_preview.is_some());
                        assert_eq!(
                            editor.canvas_frame.layout.unwrap().0.composition.size(),
                            [400, 600]
                        );
                        draw(&device, &queue, &context, &mut renderer, output);

                        let expected = if source {
                            inspection_capture(editor, 2.)
                        } else {
                            positive_capture(editor)
                        };
                        let image = preview_image(editor, &expected);
                        let pixels = image_pixels(&device, &queue, &image);
                        assert!(
                            pixels
                                .iter()
                                .all(|pixel| pixel.iter().all(|channel| channel.is_finite())
                                    && pixel[3] > 0.)
                        );
                        assert!(
                            !editor.document.visit.preview.working.preparing()
                                && editor
                                    .document
                                    .visit
                                    .preview
                                    .working
                                    .requested_source()
                                    .is_none()
                                && !editor.measurement_pending()
                                && editor.document.export.operation.is_none(),
                            "pending preview scheduled authoritative work"
                        );
                    }
                }

                assert!(
                    saw_preparation,
                    "the viewer must report that the photo is still loading"
                );
                editor.document.set_target(OutputTarget::DisplayP3);
                assert_eq!(editor.document.accepted().project, before);
            });
        });
    });
}

#[test]
fn cached_selected_images_do_not_alias_filmstrip_processing() {
    pollster::block_on(async {
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let mut editor = super::super::tests::fixture();
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        editor.initialize_viewer(renderers.renderer(&queue));
        editor.document.thumbnails =
            (Thumbnails::with_disk(device.clone(), queue.clone(), renderers.clone(), None))
                .with_sources(editor.document.cache.clone());
        let path = directory.path().join("selected.ARW");
        let id = add_source(&mut editor, path.clone());
        let image = renderers
            .renderer(&queue)
            .resident_proxy(
                &proxy(),
                editor.document.accepted().fixture_area(id),
                OutputTarget::DisplayP3,
            )
            .unwrap();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.browse_photo(id, cx);
                editor.document.source = true;
                editor.source_exposure = 2.;
                let inspection = inspection_capture(editor, 2.);
                let context = egui::Context::default();
                let mut renderer = egui_wgpu::Renderer::new(
                    &device,
                    wgpu::TextureFormat::Rgba16Float,
                    Default::default(),
                );
                draw(
                    &device,
                    &queue,
                    &context,
                    &mut renderer,
                    frame(editor, &context, cx),
                );
                let selected = preview_image(editor, &inspection);
                let before = image_pixels(&device, &queue, &selected);
                assert!(before.iter().all(|pixel| pixel[3] == 1.));
                assert!(!Arc::ptr_eq(image.texture(), &selected));

                let photograph = positive_capture(editor);
                let root = pollster::block_on(image.capture_calculation(&photograph)).unwrap();
                let mut encoder = device.create_command_encoder(&Default::default());
                assert!(
                    image
                        .prepare_calculation(&device, &mut encoder, &root)
                        .unwrap()
                );
                queue.submit([encoder.finish()]);
                let card = image_pixels(&device, &queue, image.texture());
                assert!(card.iter().all(|pixel| pixel[3] == 1.));
                assert!(
                    card.iter()
                        .zip(&before)
                        .any(|(a, b)| (a[0] - b[0]).abs() > 0.001)
                );

                draw(
                    &device,
                    &queue,
                    &context,
                    &mut renderer,
                    frame(editor, &context, cx),
                );
                let still_selected = preview_image(editor, &inspection);
                assert!(Arc::ptr_eq(&still_selected, &selected));
                assert_same_pixels(&image_pixels(&device, &queue, &still_selected), &before);
            });
        });
    });
}

#[test]
fn pending_replacements_ignore_old_ready_and_clear_on_failure_or_document_work() {
    pollster::block_on(async {
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let editor = super::super::tests::fixture();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.initialize_viewer(
                    crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue),
                );
                editor.document.thumbnails = (Thumbnails::with_disk(
                    device.clone(),
                    queue,
                    Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
                    None,
                ))
                .with_sources(editor.document.cache.clone());
                let a = directory.path().join("a.ARW");
                let b = directory.path().join("b.ARW");
                let a_id = add_source(editor, a);
                let b_id = add_source(editor, b);

                editor.browse_photo(a_id, cx);
                let obsolete = crate::editor::source::testing::pending(editor, cx);
                editor.browse_photo(b_id, cx);
                let _ = obsolete.send(Err("obsolete".into()));
                assert_eq!(editor.document.visit.current_source, Some(b_id));
                assert!(!editor.interaction_blocked());
                assert!(editor.document.visit.pending_preview.is_some());
                assert!(editor.document.visit.source.ready.is_none());

                crate::editor::source::testing::complete(editor, Err("current load failed".into()));
                assert!(!editor.interaction_blocked());
                assert!(editor.document.visit.pending_preview.is_none());
                assert!(editor.document.visit.selection_timing.is_none());
                assert_eq!(editor.status.get(), "current load failed");

                let failed = editor.visit_lifetime();
                editor.browse_photo(b_id, cx);
                assert!(failed.upgrade().is_some());
                assert_eq!(editor.status.get(), "current load failed");
                assert!(editor.document.visit.pending_preview.is_none());
                assert!(!editor.document.visit.source.pending());

                editor.browse_photo(a_id, cx);
                editor.browse_photo(b_id, cx);
                assert!(editor.document.visit.pending_preview.is_some());
                assert_eq!(editor.document.visit.current_source, Some(b_id));
                editor.new_project();
                assert!(
                    editor.document.visit.pending_preview.is_none()
                        && editor.document.visit.selection_timing.is_none()
                );
                assert!(!editor.interaction_blocked());
                assert!(editor.document.accepted().project.sources.is_empty());
            });
            app.pump();
            app.read(|editor| {
                assert_eq!(editor.status.get(), "Project ready");
                assert!(editor.document.accepted().project.sources.is_empty());
            });
        });
    });
}

#[test]
fn incompatible_cached_sources_keep_the_loading_placeholder() {
    pollster::block_on(async {
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let editor = super::super::tests::fixture();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.document.thumbnails = (Thumbnails::with_disk(
                    device.clone(),
                    queue,
                    Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
                    None,
                ))
                .with_sources(editor.document.cache.clone());
                let path = directory.path().join("selected.ARW");
                let id = add_source(editor, path.clone());
                let other = add_source(editor, directory.path().join("other.ARW"));
                editor.browse_photo(id, cx);
                assert!(editor.document.visit.pending_preview.is_some());
                assert!(editor.document.visit.source.ready.is_none());
                assert!(!editor.interaction_blocked());
                editor.document.thumbnails.seed(
                    editor
                        .document
                        .accepted()
                        .source_key(id)
                        .unwrap()
                        .development(),
                    editor.document.accepted().file_key(&path),
                    proxy(),
                );
                let changed = path.with_file_name("changed.ARW");
                editor
                    .document
                    .fixture()
                    .project
                    .source_mut(id)
                    .unwrap()
                    .path = changed.clone();
                serde_json::to_value(&editor.document.accepted().project).unwrap();
                editor.browse_photo(other, cx);
                editor.browse_photo(id, cx);
                assert!(editor.document.visit.pending_preview.is_none());
                assert!(editor.document.visit.source.pending());

                assert_eq!(editor.document.visit.current_source, Some(id));
                let requested = editor.document.visit.source.requested_file().unwrap();
                assert_eq!(requested.path(), changed);
                assert!(
                    editor.document.accepted().source_key(id).is_err(),
                    "the mismatched seed is not a resolved development"
                );
            });
        });
    });
}

#[test]
fn project_correction_changes_preserve_pending_camera_samples() {
    pollster::block_on(async {
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let mut editor = super::super::tests::fixture();
        editor.initialize_viewer(
            crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue),
        );
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.document.thumbnails = (Thumbnails::with_disk(
                    device.clone(),
                    queue,
                    Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
                    None,
                ))
                .with_sources(editor.document.cache.clone());
                let path = directory.path().join("corrected.ARW");
                let id = add_source(editor, path.clone());
                let source = editor
                    .document
                    .accepted()
                    .project
                    .source(id)
                    .unwrap()
                    .clone();
                *editor
                    .document
                    .fixture()
                    .project
                    .input
                    .flat_field_mut()
                    .unwrap() = Some(crate::flat_field::FlatFieldSettings::new(
                    source.path.clone(),
                    Arc::new(
                        crate::flat_field::FlatField::from_nodes(
                            [12, 7, 864, 576],
                            [2, 2],
                            vec![DVec3::splat(1.1); 4],
                        )
                        .unwrap(),
                    ),
                ));
                pollster::block_on(editor.correction().wait_until_ready()).unwrap();
                let before = editor.document.accepted().project.clone();
                editor.browse_photo(id, cx);
                assert_eq!(editor.document.accepted().project, before);
                let proxy = editor
                    .document
                    .visit
                    .pending_preview
                    .as_ref()
                    .unwrap()
                    .proxy
                    .clone();
                *editor
                    .document
                    .fixture()
                    .project
                    .input
                    .flat_field_mut()
                    .unwrap() = None;
                editor.document.correction = None.into();
                editor.validate_pending_preview();
                assert!(
                    proxy.same_source(
                        &editor
                            .document
                            .visit
                            .pending_preview
                            .as_ref()
                            .unwrap()
                            .proxy
                    )
                );
                assert!(!editor.interaction_blocked());
                assert!(editor.document.visit.source.ready.is_none());
                assert!(editor.document.visit.source.pending());
            });
        });
    });
}

#[test]
fn a_working_frame_retires_the_cached_proxy_only_when_it_can_paint() {
    let (device, queue) = pollster::block_on(gpu());
    let file = crate::raw_fixture::bayer_dng();
    let path = file.path().to_owned();
    let mut editor = super::super::tests::fixture();
    editor
        .document
        .fixture()
        .import(std::slice::from_ref(&path))
        .unwrap();
    let id = editor.document.accepted().project.sources[0].id;
    let (provider, held) =
        crate::editor::source::provider_fixture::ProviderFixture::holding_after_acquisition(
            source_loading::SourceLoader::new().provider(None),
            |_, priority| priority == source_loading::Priority::Foreground,
        );
    let display = crate::editor::display::DisplayFixture::for_device(&device);
    editor.initialize_viewer(display.renderer(&queue));
    editor.source_backend = Some(provider);
    editor.document.thumbnails = editor.thumbnails_without_disk();
    let scan =
        DevelopedSource::open(&path, editor.document.accepted().project.acquisition_wb()).unwrap();
    let file_key = editor.document.accepted().file_key(&path);
    editor.document.thumbnails.seed(
        editor
            .document
            .accepted()
            .source_key(id)
            .unwrap()
            .development(),
        file_key,
        Arc::new(Proxy::from_source(&scan).unwrap()),
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.browse_photo(id, cx);
            editor.memory_pressure = memory::Pressure::Critical;
            editor.apply_cache_budgets();
        });
        let source = held.wait_in(app, Duration::from_secs(10));
        app.read(|editor| {
            let native_key = tests::key(&editor.document.accepted(), id)
                .source
                .store_key()
                .unwrap();
            assert!(
                editor
                    .document
                    .thumbnails
                    .sources
                    .get_proxy(&native_key)
                    .is_some()
            );
            assert!(editor.document.visit.pending_preview.is_some());
            assert!(editor.document.visit.source.ready.is_none());
        });

        assert!(source.resume());
        app.run_until(Duration::from_secs(10), |editor| {
            editor.document.visit.source.ready.is_some()
        });
        app.update(|editor| {
            let visit = &editor.document.visit;
            let cached = &visit.pending_preview.as_ref().unwrap().proxy;
            assert!(!visit.preview.preparing_proxy());
            assert!(visit.preview.developed_proxy().unwrap().same_source(cached));

            assert!(!editor.interaction_blocked());
            editor.document.source = false;
            let area = editor.document.visit.source.ready.as_ref().unwrap().area();
            editor.canvas_frame.layout = Some((
                editor.document.visit.viewport.layout(
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.)),
                    area,
                    1.,
                ),
                1.,
            ));
            assert!(
                editor.scope_request().is_none(),
                "readiness and layout are not a displayed image"
            );
        });

        let context = egui::Context::default();
        let mut renderer = egui_wgpu::Renderer::new(
            &device,
            wgpu::TextureFormat::Rgba16Float,
            Default::default(),
        );
        let mut paint = |app: &crate::application::test_support::TestApplication<'_, Editor>| {
            let output = app.enter(|editor, cx| frame(editor, &context, cx));
            draw(&device, &queue, &context, &mut renderer, output);
        };
        paint(app);
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.visit.preview.working.support_ready()
        });

        let presentation = app.update(|editor| {
            std::mem::replace(
                &mut editor.display.presentation,
                Err(Error::Gpu("test presentation unavailable".into())),
            )
        });
        paint(app);
        app.read(|editor| {
            assert!(editor.document.visit.preview.working.displayed.is_some());
            assert!(editor.canvas_frame.displayed.is_none());
            assert!(editor.document.visit.pending_preview.is_some());
        });

        // A later pass must not mistake the rejected candidate for a drawable frame.
        paint(app);
        app.update(|editor| {
            assert!(editor.canvas_frame.displayed.is_none());
            assert!(editor.document.visit.pending_preview.is_some());
            editor.display.presentation = presentation;
            editor.document.visit.preview.working.clear();
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            paint(app);
            if app.read(|editor| editor.document.visit.preview.working.displayed.is_some()) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the native working view never reached paint"
            );
            app.pump();
            std::thread::sleep(Duration::from_millis(2));
        }
        app.read(|editor| {
            let scope = editor.scope_request().unwrap();
            let ready = editor.document.visit.source.ready.as_ref().unwrap();
            assert!(scope.view().matches_camera(&ready.developed));
            let working = editor
                .document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .unwrap();
            assert!(Arc::ptr_eq(scope.view(), working));
            assert!(editor.document.visit.pending_preview.is_none());
            assert!(editor.document.visit.preview.fallback.demand().is_none());
            let timing = editor.document.visit.selection_timing.as_ref().unwrap();
            assert!(
                timing.ready_was_painted(),
                "the first preferred paint must count as ready"
            );
        });
    });
}

#[test]
fn local_snapshots_reach_pending_previews_without_rebuilding_camera_sources() {
    use crate::{
        adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
        geometry::SourcePoint,
        project::AdjustmentLayers,
    };
    pollster::block_on(async {
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let editor = super::super::tests::fixture();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                let renderers =
                    Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
                editor.document.thumbnails =
                    (Thumbnails::with_disk(device.clone(), queue.clone(), renderers.clone(), None))
                        .with_sources(editor.document.cache.clone());
                let display = renderers.renderer(&queue);
                editor.initialize_viewer(display.clone());
                let path = directory.path().join("local.ARW");
                let id = add_source(editor, path.clone());

                let document = editor.document.accepted();
                let source_key =
                    SourceKey::for_document(document.project.source(id).unwrap(), &document);
                let retained = editor
                    .document
                    .thumbnails
                    .sources
                    .get_proxy(&source_key.store_key_at(&path).unwrap())
                    .unwrap();

                let mut layers = AdjustmentLayers::default();
                layers
                    .add(
                        "Linear".into(),
                        AdjustmentLayer {
                            mask: AdjustmentLayerCoverage::Linear {
                                start: SourcePoint([12., 7.]),
                                end: SourcePoint([876., 583.]),
                            },
                            grade: GradeSettings {
                                exposure: 1.,
                                ..Default::default()
                            },
                            enabled: true,
                            invert: false,
                            strength: 0.7,
                        },
                    )
                    .unwrap();
                editor
                    .document
                    .fixture()
                    .project
                    .source_mut(id)
                    .unwrap()
                    .adjustment_layers = Some(layers);

                editor.browse_photo(id, cx);
                assert!(editor.document.visit.source.pending());
                assert!(editor.document.visit.pending_preview.is_some());
                assert!(!editor.interaction_blocked());
                assert!(editor.document.visit.source.ready.is_none());
                let captured = positive_capture(editor);

                let area = editor.document.accepted().fixture_area(id);
                let control = display.camera_proxy(&retained, area).unwrap();

                let context = egui::Context::default();
                let mut renderer = egui_wgpu::Renderer::new(
                    &device,
                    wgpu::TextureFormat::Rgba16Float,
                    Default::default(),
                );
                for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                    editor.document.set_target(target);
                    let control_pixels = |editor: &Editor, expected: &PhotographRequest| {
                        let frame = editor
                            .document
                            .visit
                            .preview
                            .fallback
                            .rendered()
                            .unwrap()
                            .frame();
                        let image = pollster::block_on(display.request_frame(
                            &control,
                            frame,
                            expected.clone(),
                            target,
                        ))
                        .unwrap()
                        .unwrap();
                        assert!(display.finish_frame(&image, &|| false).unwrap());
                        image_pixels(&device, &queue, image.texture())
                    };
                    let mut positive_pixels = None;

                    for source_mode in [false, true] {
                        editor.document.source = source_mode;
                        editor.source_exposure = 2.;
                        draw(
                            &device,
                            &queue,
                            &context,
                            &mut renderer,
                            frame(editor, &context, cx),
                        );
                        let positive = editor
                            .thumbnail_request(
                                editor.document.accepted().project.source(id).unwrap(),
                            )
                            .unwrap();
                        assert!(positive == captured);
                        let expected = if source_mode {
                            inspection_capture(editor, 2.)
                        } else {
                            positive
                        };
                        let actual =
                            image_pixels(&device, &queue, &preview_image(editor, &expected));
                        assert_same_pixels(&actual, &control_pixels(editor, &expected));
                        if !source_mode {
                            positive_pixels = Some(actual);
                        }
                        assert!(
                            !editor.document.visit.preview.working.preparing()
                                && editor
                                    .document
                                    .visit
                                    .preview
                                    .working
                                    .requested_source()
                                    .is_none(),
                            "cached preview must not schedule full-source work"
                        );
                    }

                    editor.document.source = false;
                    {
                        let mut document = editor.document.fixture();
                        let layers = document
                            .project
                            .source_mut(id)
                            .unwrap()
                            .adjustment_layers
                            .as_mut()
                            .unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| layer.invert = true)
                            .unwrap();
                    }
                    draw(
                        &device,
                        &queue,
                        &context,
                        &mut renderer,
                        frame(editor, &context, cx),
                    );
                    let edited = editor
                        .thumbnail_request(editor.document.accepted().project.source(id).unwrap())
                        .unwrap();
                    assert!(edited != captured);
                    let actual = image_pixels(&device, &queue, &preview_image(editor, &edited));
                    assert_same_pixels(&actual, &control_pixels(editor, &edited));
                    assert!(
                        actual
                            .iter()
                            .zip(positive_pixels.as_ref().unwrap())
                            .any(|(a, b)| (0..3)
                                .any(|channel| (a[channel] - b[channel]).abs() > 1e-4)),
                        "inverting the nonneutral local must visibly change the rendered preview"
                    );
                    assert!(Arc::ptr_eq(
                        &editor
                            .document
                            .thumbnails
                            .sources
                            .get_proxy(&source_key.store_key_at(&path).unwrap())
                            .unwrap(),
                        &retained
                    ));
                    {
                        let mut document = editor.document.fixture();
                        let layers = document
                            .project
                            .source_mut(id)
                            .unwrap()
                            .adjustment_layers
                            .as_mut()
                            .unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| layer.invert = false)
                            .unwrap();
                    }
                }
                serde_json::to_value(&editor.document.accepted().project).unwrap();
            });
        });
    });
}
