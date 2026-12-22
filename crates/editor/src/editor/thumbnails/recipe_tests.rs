use super::*;
use crate::photographic::parameters::ProcessingParameters;
use crate::repair::{RepairMask, RepairOrigin, nearest_offset};

#[cfg(target_os = "macos")]
mod pixel_tests;

pub(super) fn gpu() -> (wgpu::Device, crate::gpu::submission::Queue) {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    })
}

fn document() -> Document {
    let mut document = Document::default();
    document
        .import(
            &[PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw/patches.dng")],
        )
        .unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    document
}

fn no_native_thumbnails(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
) -> Thumbnails {
    let backend = source_loading::SourceLoader::new().provider(None);
    let provider =
        crate::editor::source::provider_fixture::ProviderFixture::observing(backend, |key, _| {
            panic!(
                "cached navigation must not request the RAW: {:?}",
                key.path()
            );
        });
    Thumbnails::with_provider(
        device,
        queue,
        &crate::editor::display::DisplayFixture::for_device(device),
        None,
        provider,
    )
}

pub(super) fn assert_changed_pixels(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    a: &Product,
    b: &Product,
) {
    use crate::preview_readback::image_pixels;
    let a = image_pixels(device, queue, a.texture());
    let b = image_pixels(device, queue, b.texture());
    assert_eq!(a.len(), b.len());
    assert!(
        a.iter()
            .zip(&b)
            .any(|(a, b)| { (0..3).any(|channel| (a[channel] - b[channel]).abs() > 0.001) })
    );
}

fn complete(
    thumbnails: &mut Thumbnails,
    document: &Document,
    key: ImageKey,
) -> Result<Arc<Product>, String> {
    let id = key.source.id;
    thumbnails.processed.protect_images(vec![key.clone()]);
    let job = tests::service_job(
        thumbnails,
        key.clone(),
        document.source_path(id).unwrap(),
        true,
    );
    tests::complete_service_request(thumbnails, document, job);
    thumbnails
        .processed
        .cache
        .get(&key)
        .expect("current result")
        .clone()
}

#[test]
fn authored_positive_cards_keep_grade_reuse_and_freshness() {
    let (device, queue) = gpu();
    let mut thumbnails = no_native_thumbnails(&device, &queue);
    let mut document = document();
    let id = document.project.sources[0].id;
    let scan = DevelopedSource::open(
        &document.source_path(id).unwrap(),
        document.project.acquisition_wb(),
    )
    .unwrap();
    let proxy = Arc::new(Proxy::from_source(&scan).unwrap());
    thumbnails.seed(
        document.source_key(id).unwrap().development(),
        FileKey::new(&document.source_path(id).unwrap()),
        proxy,
    );
    drop(scan);
    let plain_key = tests::key(&document, id);
    let started = std::time::Instant::now();
    let plain = complete(&mut thumbnails, &document, plain_key.clone()).unwrap();
    println!(
        "positive_thumbnail_proxy_seconds={:.6}",
        started.elapsed().as_secs_f64()
    );
    assert!(
        plain.positive().is_some(),
        "the cached camera proxy must become a graded positive without original reconstruction"
    );
    assert!(plain_key.current_recipe(&document));
    thumbnails.processed.protect_images(vec![plain_key.clone()]);
    thumbnails.set_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    thumbnails.processed.set_budget(0);
    thumbnails.release_seed();
    let source_key = plain_key.source.store_key().unwrap();
    assert!(thumbnails.sources.get_proxy(&source_key).is_none());
    let mut layers = crate::project::AdjustmentLayers::default();
    layers
        .add(
            "Linear".into(),
            crate::adjustment_layers::AdjustmentLayer {
                mask: crate::adjustment_layers::AdjustmentLayerCoverage::Linear {
                    start: crate::geometry::SourcePoint([0., 0.]),
                    end: crate::geometry::SourcePoint([256., 192.]),
                },
                grade: GradeSettings {
                    exposure: 0.75,
                    ..Default::default()
                },
                enabled: true,
                invert: false,
                strength: 1.,
            },
        )
        .unwrap();
    document.project.source_mut(id).unwrap().adjustment_layers = Some(layers);
    let mut graded_key = tests::key(&document, id);
    graded_key.target = OutputTarget::Srgb;
    let graded = complete(&mut thumbnails, &document, graded_key.clone()).unwrap();
    assert!(graded.positive().is_some());
    assert_changed_pixels(&device, &queue, &plain, &graded);
    assert!(!Arc::ptr_eq(plain.texture(), graded.texture()));
    assert_eq!(graded.byte_len(), plain.byte_len());
    assert!(Arc::ptr_eq(
        &plain.positive().unwrap().camera,
        &graded.positive().unwrap().camera
    ));
    thumbnails
        .processed
        .protect_images(vec![graded_key.clone()]);
    assert!(
        !thumbnails.processed.cache.contains(&plain_key),
        "replacement completion must retire the carried old card at zero optional retention"
    );
    let layers = document
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 1.)
        .unwrap();
    let failed_key = tests::key(&document, id);
    thumbnails
        .processed
        .protect_images(vec![failed_key.clone()]);
    thumbnails
        .processed
        .cache
        .insert(failed_key.clone(), Err("grade range rejection".into()));
    thumbnails.processed.protect_images(vec![failed_key]);
    assert!(
        thumbnails.processed.cache.contains(&graded_key),
        "a failed downstream grade must not discard compatible visible neutral content"
    );
    let layers = document
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.25)
        .unwrap();
    let readmitted = complete(&mut thumbnails, &document, tests::key(&document, id)).unwrap();
    assert!(readmitted.positive().is_some());
    assert_changed_pixels(&device, &queue, &graded, &readmitted);

    assert!(
        !graded_key.current_recipe(&document),
        "a changed grade must still reject stale results"
    );
}

#[test]
fn cached_proxy_finishes_repair_bearing_navigation_cards_without_a_developable_raw() {
    let (device, queue) = gpu();
    let mut thumbnails = no_native_thumbnails(&device, &queue);
    // This document has locator-only files, not decodable RAWs: the published
    // camera proxy is the only available image source.
    let mut document = tests::fixture();
    document.project.set_dmin(Some([0.8; 3]));
    let id = document.project.sources[0].id;
    thumbnails.seed(
        document.source_key(id).unwrap().development(),
        FileKey::new(&document.source_path(id).unwrap()),
        Arc::new(
            Proxy::from_cached(
                [8, 6],
                vec![[5000., 7000., 9000., 0.]; 48],
                glam::DMat3::IDENTITY,
            )
            .unwrap(),
        ),
    );
    let plain = complete(&mut thumbnails, &document, tests::key(&document, id)).unwrap();
    assert!(plain.positive().is_some());
    let layers = document
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.5)
        .unwrap();
    let graded = complete(&mut thumbnails, &document, tests::key(&document, id)).unwrap();
    assert!(graded.positive().is_some());
    assert_changed_pixels(&device, &queue, &plain, &graded);
    document
        .project
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([120, 60], [3, 3], vec![true; 9]).unwrap(),
            RepairOrigin::Manual,
            [-64, 0],
        )
        .unwrap();
    thumbnails.processed.cache.retain(|_, _| false);
    let card = complete(&mut thumbnails, &document, tests::key(&document, id)).unwrap();
    assert!(
        card.positive().is_some(),
        "accepted repairs must not prevent cached navigation feedback"
    );
}

#[test]
fn thumbnail_looks_apply_to_proxy_pixels_even_when_the_document_has_repairs() {
    use crate::colour_treatments::{Lut3D, LutAsset};
    let (device, queue) = gpu();
    let mut thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue.clone(),
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    let mut document = document();
    let id = document.project.sources[0].id;
    document
        .project
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([120, 60], [3, 3], vec![true; 9]).unwrap(),
            RepairOrigin::Manual,
            [-64, 0],
        )
        .unwrap();
    let plain = complete(&mut thumbnails, &document, tests::key(&document, id)).unwrap();
    assert!(plain.positive().is_some());
    thumbnails.set_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    let lut = Arc::new(Lut3D::new(2, [-0.5; 3], [1.1; 3], vec![[0.4, 0.3, 0.2]; 8]).unwrap());
    document.project.rendering.lut = Some(Arc::new(LutAsset::new("Card look".into(), lut.clone())));
    let key = tests::key(&document, id);
    let looked = complete(&mut thumbnails, &document, key.clone()).unwrap();
    assert!(looked.positive().is_some());
    assert_changed_pixels(&device, &queue, &plain, &looked);
    assert_eq!(looked.byte_len(), plain.byte_len());
    document.project.rendering.lut = None;
    assert!(!key.current_recipe(&document));
    let restored = complete(&mut thumbnails, &document, tests::key(&document, id)).unwrap();
    assert!(restored.positive().is_some());
    assert_eq!(
        crate::preview_readback::image_pixels(&device, &queue, restored.texture()),
        crate::preview_readback::image_pixels(&device, &queue, plain.texture())
    );
}

#[test]
fn a_cold_target_keeps_the_painted_camera_until_the_replacement_draw() {
    let (device, queue) = gpu();
    let mut thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue.clone(),
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    let mut document = document();
    document.project.set_dmin(None);
    let id = document.project.sources[0].id;
    thumbnails.visible = vec![id];
    let mut key = tests::key(&document, id);
    let camera = |thumbnails: &mut Thumbnails, key| {
        let product = complete(thumbnails, &document, key).unwrap();
        let Product::Camera(image) = product.as_ref() else {
            panic!("expected camera");
        };
        image.clone()
    };
    let request = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
    let draw = |prepared: &PreparedCamera| {
        let mut encoder = device.create_command_encoder(&Default::default());
        prepared.encode(&device, &mut encoder).unwrap();
        queue.submit([encoder.finish()]);
        crate::preview_readback::image_pixels(&device, &queue, prepared.texture())
    };
    let first = camera(&mut thumbnails, key.clone());
    let root = pollster::block_on(first.capture_calculation(&request)).unwrap();
    let pixels = draw(&pollster::block_on(first.request_calculation(root)).unwrap());
    assert!(pixels.iter().any(|pixel| pixel[3] == 1. && pixel[0] > 0.));
    let original = Arc::downgrade(first.texture());
    drop(first);

    key.target = OutputTarget::Srgb;
    let next = camera(&mut thumbnails, key);
    let mut provider = ThumbnailProvider::default();
    let Some(ThumbnailPixels::Finished(previous)) = provider
        .resident(&thumbnails, &next, request.clone())
        .unwrap()
    else {
        panic!("the first draw for a new target must keep the painted texture while compiling");
    };
    assert!(Arc::ptr_eq(&previous, &original.upgrade().unwrap()));
    assert_eq!(
        crate::preview_readback::image_pixels(&device, &queue, &previous),
        pixels
    );
    drop(previous);
    thumbnails.composing = provider.composing;
    thumbnails.finish_visible_draws();
    assert!(
        next.painted_texture().is_none(),
        "preparation must not publish pixels"
    );
    let Some(ThumbnailPixels::Camera(ready)) = ThumbnailProvider::default()
        .resident(&thumbnails, &next, request.clone())
        .unwrap()
    else {
        panic!("expected the new recording");
    };
    let actual = draw(&ready);
    let root = pollster::block_on(next.capture_calculation(&request)).unwrap();
    assert!(next.prepared(&root));
    let mut encoder = device.create_command_encoder(&Default::default());
    next.encode_calculation(&device, &mut encoder, &root)
        .unwrap();
    queue.submit([encoder.finish()]);
    assert_eq!(
        actual,
        crate::preview_readback::image_pixels(&device, &queue, next.texture())
    );
    thumbnails.clear_visible();
    assert!(original.upgrade().is_none());
}

#[test]
fn resident_and_worker_cards_share_the_display_calculation_resources_across_paints() {
    use crate::colour_treatments::{monochrome, reproduction::Selection};
    let (device, queue) = gpu();
    let mut thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue.clone(),
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    let mut document = document();
    let id = document.project.sources[0].id;
    let native = crate::scan::DevelopedSource::open(
        &document.source_path(id).unwrap(),
        document.project.acquisition_wb(),
    )
    .unwrap();
    let proxy = Proxy::from_source(&native).unwrap();
    let image = thumbnails
        .processed
        .gpu
        .as_ref()
        .unwrap()
        .resident_proxy(&proxy, document.fixture_area(id), OutputTarget::DisplayP3)
        .unwrap();
    document.project.rendering.reproduction =
        Some(Selection::BlackAndWhitePrint(monochrome::Paper::default().into()).record());
    let key = tests::key(&document, id);
    let request = PhotographRequest::Recipe(key.version.recipe().unwrap().clone());
    let context = egui::Context::default();
    thumbnails.repaint.set(context.clone()).unwrap();
    let settle = || {
        for _ in 0..4 {
            context
                .run_ui(Default::default(), |_| {})
                .textures_delta
                .clear();
        }
        assert!(!context.has_requested_repaint());
    };
    settle();
    let mut first = ThumbnailProvider::default();
    let cold = first
        .resident(&thumbnails, &image, request.clone())
        .unwrap();
    assert!(cold.is_none());
    thumbnails.composing = first.composing;
    let queued = thumbnails.composing[0].drawing.clone();
    let worker = complete(&mut thumbnails, &document, key.clone()).unwrap();
    assert!(
        context.has_requested_repaint(),
        "the suspended card must wake"
    );
    assert!(worker.positive().is_some());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("second.dng");
    std::fs::copy(document.source_path(id).unwrap(), &path).unwrap();
    document.import(&[path]).unwrap();
    let second = tests::key(&document, document.project.sources[1].id);
    let extra = second.estimated_product_bytes();
    let budget = thumbnails.processed.cache.measured_bytes() + extra;
    thumbnails.processed.set_budget(budget - 1);
    assert!(!thumbnails.processed.can_retain(&second));
    thumbnails.processed.set_budget(budget);
    assert!(
        thumbnails.processed.can_retain(&second),
        "only new card storage needs admission"
    );
    assert!(key.estimated_product_bytes() >= worker.byte_len());
    let mut next = ThumbnailProvider::default();
    let ThumbnailPixels::Camera(ready) = pollster::block_on(queued.clone()).unwrap() else {
        panic!("the new camera image still needs its first recording");
    };
    let Some(ThumbnailPixels::Camera(recording)) =
        next.resident(&thumbnails, &image, request.clone()).unwrap()
    else {
        panic!("the worker completed the shared bake and recording");
    };
    assert!(Arc::ptr_eq(&ready, &recording));
    thumbnails.composing = next.composing;
    assert!(thumbnails.composing.is_empty());
    settle();
    assert!(
        ThumbnailProvider::default()
            .resident(&thumbnails, &image, request)
            .unwrap()
            .is_some()
    );

    assert!(
        !context.has_requested_repaint(),
        "a ready card must not request another paint"
    );

    drop((ready, recording, image, queued));
    // The completed card has no graph. A new demand after all graph users have
    // left should still reuse the warm process.
    let renderer = thumbnails.processed.gpu.as_ref().unwrap();
    let request = || {
        renderer.retained_thumbnail(
            worker.positive().unwrap().camera.clone(),
            key.version.recipe().unwrap().clone(),
            key.target,
        )
    };
    let mut editor = Editor::state();
    editor.initialize_viewer(renderer.clone());
    editor.gpu = Some(crate::editor::GpuHandles {
        evaluation: renderer.evaluation().clone(),
        queue: queue.clone(),
    });
    editor.memory_pressure = memory::Pressure::Normal;
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    use futures_util::FutureExt;
    assert!(
        request().now_or_never().unwrap().is_ok(),
        "evaluation zero leaves the colour cache warm"
    );
    editor.memory_pressure = memory::Pressure::Critical;
    editor.apply_cache_budgets();
    let _pause = crate::background::testing::pause();
    assert!(
        request().now_or_never().is_none(),
        "pressure evicts the process even while its card is live"
    );
}

#[test]
fn grading_keeps_the_previous_card_visible_and_replacement_does_not_accumulate_versions() {
    let (device, queue) = gpu();
    let presentation = pollster::block_on(Presentation::new(&device)).unwrap();
    let mut thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue.clone(),
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    let document = document();
    let id = document.project.sources[0].id;
    let initial_key = tests::key(&document, id);
    complete(&mut thumbnails, &document, initial_key).unwrap();
    let Some(Services::Production(worker)) = thumbnails.processed.services.clone() else {
        panic!("fixture requires the production thumbnail worker");
    };
    let (commands, requests) = mpsc::channel();
    thumbnails.processed.services = Some(Services::Controlled(commands));
    let mut editor = Editor::state();
    editor.display.presentation = Ok(presentation);
    editor.document = document.into();
    editor.document.thumbnails = thumbnails.with_sources(editor.document.cache.clone());
    editor.load_input(editor.document.accepted().project.input.clone());
    editor.document.viewer.set_id(Some(id));
    let context = egui::Context::default();
    context.enable_accesskit();
    crate::application::test_support::with_application(editor, |app| {
        let frame = |app: &mut crate::application::test_support::TestApplication<'_, Editor>| {
            let mut output = app.enter(|editor, cx| {
                context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 800.),
                        )),
                        ..Default::default()
                    },
                    |ui| editor.filmstrip(ui, cx),
                )
            });
            output.textures_delta.clear();
            output
        };
        let gamma = app.read(|e| e.document.accepted().project.input.gamma());
        for (index, (exposure, gamma)) in [(0.25, gamma), (0.5, gamma), (0.75, gamma), (1., 1.2)]
            .into_iter()
            .enumerate()
        {
            app.update(|editor| {
                if index == 3 {
                    editor.document.thumbnails.card_limit = 0;
                    editor.set_cache_limits(cache_limits::CacheLimits {
                        cpu_bytes: 0,
                        gpu_bytes: 0,
                    });
                }
                editor.document.fixture().project.set_gamma(gamma);
                editor.set_gamma(gamma);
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
                        .edit(layers.records()[0].id, |layer| {
                            layer.grade.exposure = exposure
                        })
                        .unwrap();
                }
                editor.set_test_photo_settings(|photo| photo.exposure = exposure);
            });
            let mut output = frame(app);
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
                "grading must not replace the existing image with a blank/JPEG"
            );
            if index == 0 {
                let rect = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Callback(callback) => Some(callback.rect),
                        _ => None,
                    })
                    .unwrap();
                let mut renderer = egui_wgpu::Renderer::new(
                    &device,
                    wgpu::TextureFormat::Rgba16Float,
                    Default::default(),
                );
                let size = [1120, 800];
                let pixels = super::clipping_tests::paint(
                    &device,
                    &queue,
                    &context,
                    &mut renderer,
                    egui::FullOutput {
                        shapes: output.shapes.clone(),
                        pixels_per_point: output.pixels_per_point,
                        ..Default::default()
                    },
                    false,
                    size,
                );
                let center = rect.center() * output.pixels_per_point;
                assert!(
                    pixels[center.y as usize * size[0] as usize + center.x as usize][..3]
                        .iter()
                        .any(|&value| value & 0x7fff != 0),
                    "the finished graded thumbnail must paint pixels while its replacement is pending"
                );
            }
            assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.job.text=="…")));
            assert!(
                !output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some("Photo updating")),
                "a usable thumbnail should refresh without a status badge"
            );
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let submission = loop {
                app.pump();
                if let Ok(submission) = requests.try_recv() {
                    break submission;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "thumbnail never refreshed"
                );
                let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                std::thread::sleep(delay.min(Duration::from_millis(10)));
                output = frame(app);
            };
            let provider =
                app.read(|editor| editor.document.thumbnails.acquisition.clone().unwrap());
            let outcome =
                pollster::block_on(worker.clone().process(submission.job, provider)).unwrap();
            assert!(submission.reply.send(outcome).is_ok());
            let key = app.read(|editor| tests::key(&editor.document.accepted(), id));
            app.run_until(Duration::from_secs(10), |editor| {
                editor.document.thumbnails.processed.cache.contains(&key)
                    && !editor.document.thumbnails.work.pending()
            });
            app.read(|editor| {
                assert_eq!(
                    editor.document.thumbnails.processed.cache.entries.len(),
                    1,
                    "superseded grades must not compete with other roll photos for retention"
                )
            });
        }
        app.update(|editor| {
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
                    .edit(layers.records()[0].id, |layer| layer.grade.exposure = 1.25)
                    .unwrap();
            }
            let key = tests::key(&editor.document.accepted(), id);
            editor
                .document
                .thumbnails
                .processed
                .protect_images(vec![key.clone()]);
            editor
                .document
                .thumbnails
                .processed
                .cache
                .insert(key, Err("render rejected".into()));
        });
        let output = frame(app);
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
            "an authoritative error must not be hidden by old pixels"
        );
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text=="!")));
    });
}

#[test]
fn replacing_a_grade_preserves_other_photos_in_the_roll_cache() {
    let (device, queue) = gpu();
    let mut thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    let mut document = document();
    document
        .import(
            &[PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw/preview.dng")],
        )
        .unwrap();
    let first = document.project.sources[0].id;
    let other = document.project.sources[1].id;
    let first_key = tests::key(&document, first);
    let other_key = tests::key(&document, other);
    complete(&mut thumbnails, &document, first_key.clone()).unwrap();
    let other_product = complete(&mut thumbnails, &document, other_key.clone()).unwrap();
    let layers = document
        .project
        .source_mut(first)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.5)
        .unwrap();
    let replacement = tests::key(&document, first);
    complete(&mut thumbnails, &document, replacement.clone()).unwrap();
    assert!(!thumbnails.processed.cache.contains(&first_key));
    assert!(thumbnails.processed.cache.contains(&replacement));
    assert!(
        Arc::ptr_eq(
            thumbnails
                .processed
                .cache
                .get(&other_key)
                .unwrap()
                .as_ref()
                .unwrap(),
            &other_product
        ),
        "replacing one photo's grade must preserve another photo's ready pixels"
    );
}

#[test]
fn previous_thumbnail_pixels_require_the_same_photo_and_compatible_source_geometry() {
    let document = document();
    let id = document.project.sources[0].id;
    let graded = tests::key(&document, id);
    let mut inspection = graded.clone();
    inspection.version = Version::Camera;
    assert!(graded.can_show_previous(&inspection));
    assert!(
        !inspection.can_show_previous(&graded),
        "an explicit source view must not show a grade"
    );

    let mut current = graded.clone();
    let mut development = graded.source.development().unwrap().clone();
    development.white_balance[0] *= 2.;
    current.source.set_test_development(development.clone());
    assert!(
        current.can_show_previous(&graded),
        "a finished grade does not reuse camera samples"
    );
    assert!(
        !current.can_show_previous(&inspection),
        "a new calculation needs compatible samples"
    );

    development.layout.active_area[2] -= 1;
    current.source.set_test_development(development);
    assert!(!current.can_show_previous(&graded));

    let mut other = graded.clone();
    Arc::make_mut(&mut other.source.facts).file =
        FileKey::new(std::path::Path::new("changed-source.ARW"));
    assert!(!other.can_show_previous(&graded));
    other = graded.clone();
    other.source.id = SourceId(id.0 + 1);
    assert!(!other.can_show_previous(&graded));
}

#[test]
fn admission_depends_on_card_pixels_not_photographic_resources() {
    use crate::colour_treatments::{Lut3D, LutAsset, monochrome, reproduction::Selection};
    let mut document = document();
    let id = document.project.sources[0].id;
    let plain = tests::key(&document, id);
    let bytes = plain.estimated_product_bytes();
    document.project.rendering.lut = Some(Arc::new(LutAsset::new(
        "Roll".into(),
        Arc::new(Lut3D::new(33, [0.; 3], [1.; 3], vec![[0.4; 3]; 33_usize.pow(3)]).unwrap()),
    )));
    document.project.rendering.reproduction =
        Some(Selection::BlackAndWhitePrint(monochrome::Paper::default().into()).record());
    let looked = tests::key(&document, id);
    assert_ne!(plain, looked);
    assert_eq!(bytes, looked.estimated_product_bytes());
    let mut cache = Processed::new(bytes - 1);
    assert!(!cache.can_retain(&looked));
    cache.set_budget(bytes);
    assert!(cache.can_retain(&looked));
}

#[test]
fn document_thumbnails_finish_without_visible_cards_or_a_settled_main_view() {
    assert_document_cards_finish(false);
    assert_document_cards_finish(true);
}

fn assert_document_cards_finish(show_selected: bool) {
    let (device, queue) = gpu();
    let thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    let directory = tempfile::tempdir().unwrap();
    let fixture = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let paths: Vec<_> = (0..3)
        .map(|index| {
            let path = directory.path().join(format!("frame-{index}.dng"));
            std::fs::copy(&fixture, &path).unwrap();
            path
        })
        .collect();
    let mut document = Document::default();
    document.import(&paths).unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    let selected = document.project.sources[0].id;
    let mut editor = Editor::state();
    editor.document = editor.replacement(document);
    editor.document.thumbnails = thumbnails.with_sources(editor.document.cache.clone());
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 64 << 20,
    });
    editor.document.viewer.set_id(Some(selected));
    // Keep the selected view unsettled throughout real thumbnail preparation.
    let frame = crate::frame_raster::FrameRaster::full(
        editor
            .thumbnail_composition(
                editor.document.accepted().project.source(selected).unwrap(),
                editor.document.source_area(selected).unwrap(),
            )
            .unwrap(),
    )
    .unwrap();
    let target = editor.document.target();
    editor.document.viewer.preview_mut().working.observe(
        frame,
        PhotographRequest::inspection(ProcessingParameters::source()).unwrap(),
        target,
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            if show_selected {
                editor.document.thumbnails.visible = vec![selected];
            }
            editor.advance_thumbnail_demand(cx);
        });
        app.run_until(Duration::from_secs(10), |editor| {
            editor.document.thumbnails.processed.attempted_sources.len() == 3
                && editor.document.thumbnails.processed.pending.is_none()
        });
        app.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document.accepted(), editor.document.target()),
                3,
                "offscreen positives do not wait for selected-view readiness"
            );
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .cache
                    .contains(&tests::key(&editor.document.accepted(), selected))
            );
        });
        app.read(|editor| {
            assert!(!editor.document.viewer.preview().working.idle());
            assert_eq!(
                editor.document.thumbnails.processed.attempted_sources.len(),
                3
            );
            assert!(
                !editor.document.thumbnails.work.pending(),
                "completed eager cards must not loop back into preparation"
            );
        });
    });
}

#[test]
fn authored_36_positive_cards_with_a_shared_full_size_look_survive_reverse_browsing() {
    use crate::colour_treatments::{Lut3D, LutAsset};
    let (device, queue) = gpu();
    let mut thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    thumbnails.set_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 256 << 20,
    });
    let directory = tempfile::tempdir().unwrap();
    let fixture = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let paths: Vec<_> = (0..36)
        .map(|index| {
            let path = directory.path().join(format!("frame-{index}.dng"));
            std::fs::copy(&fixture, &path).unwrap();
            path
        })
        .collect();
    let mut document = Document::default();
    document.import(&paths).unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    // Use the largest supported imported grid. A constant authored LUT makes its resource
    // footprint realistic without bringing a built-in generator or photographs into this test.
    document.project.rendering.lut = Some(Arc::new(LutAsset::new(
        "Shared roll look".into(),
        Arc::new(
            Lut3D::new(
                129,
                [-0.5; 3],
                [1.1; 3],
                vec![[0.4, 0.3, 0.2]; 129_usize.pow(3)],
            )
            .unwrap(),
        ),
    )));
    for id in document.project.source_ids() {
        let product = complete(&mut thumbnails, &document, tests::key(&document, id)).unwrap();
        assert!(product.positive().is_some());
    }
    println!(
        "positive_roll ready={} entries={} charged_bytes={}",
        thumbnails.ready_count(&document, OutputTarget::DisplayP3),
        thumbnails.processed.cache.entries.len(),
        thumbnails.processed.cache.measured_bytes()
    );
    thumbnails.processed.set_budget(128 << 20);
    let mut next_target = tests::key(&document, document.project.sources[0].id);
    next_target.target = OutputTarget::Srgb;
    assert!(
        thumbnails.processed.can_retain(&next_target),
        "eager admission must not reserve another copy of an already-live LUT"
    );
    for id in document
        .project
        .source_ids()
        .rev()
        .chain(document.project.source_ids())
    {
        let key = tests::key(&document, id);
        thumbnails.processed.protect_images(vec![key.clone()]);
        assert!(
            thumbnails
                .processed
                .cache
                .get(&key)
                .is_some_and(|entry| entry.is_ok()),
            "a developed roll card was evicted despite sufficient room for its pixels"
        );
    }
    thumbnails.processed.protect_images(Vec::new());
    thumbnails.processed.set_budget(0);
    assert!(thumbnails.processed.cache.entries.is_empty());
    assert_eq!(
        thumbnails.processed.cache.measured_bytes(),
        0,
        "card storage retires with its cache owners"
    );
}

#[test]
fn repair_instructions_do_not_block_graded_navigation_cards() {
    let (device, queue) = gpu();
    let mut thumbnails = Thumbnails::with_disk(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
    );
    let mut document = document();
    let id = document.project.sources[0].id;
    let area: crate::geometry::SourceRegion = document.fixture_area(id).into();
    let clean_key = tests::key(&document, id);
    let support = RepairMask::new([area.x + 20, area.y + 20], [8, 8], vec![true; 64]).unwrap();
    let offset = nearest_offset(&support, area).unwrap();
    document
        .project
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(support, RepairOrigin::Manual, offset)
        .unwrap();
    let key = tests::key(&document, id);
    assert_eq!(
        key.version.recipe().unwrap().repairs.len(),
        1,
        "navigation captures complete intent even though proxy quality omits repair execution"
    );
    assert_ne!(key, clean_key, "a different intent requests a fresh card");
    assert!(!clean_key.current_recipe(&document));
    let card = complete(&mut thumbnails, &document, key.clone()).unwrap();
    assert!(card.positive().is_some());
    assert!(key.current_recipe(&document));

    // Erasing the last mask previews a clean card while the document still owns the repair.
    thumbnails.preview.photograph = Some((id, clean_key.version.recipe().unwrap().clone()));
    let draft = complete(&mut thumbnails, &document, clean_key.clone()).unwrap();
    assert!(draft.positive().is_some());
    assert_eq!(
        key.estimated_product_bytes(),
        clean_key.estimated_product_bytes()
    );
    assert_eq!(
        document.image_recipe(id).unwrap().repairs.len(),
        1,
        "navigation omission must not remove authoritative repair intent"
    );
}
