use super::*;
use crate::editor::display::DisplayFixture;
#[cfg(feature = "ocio-reference")]
use std::sync::atomic::AtomicU64;

#[cfg(feature = "ocio-reference")]
mod adjustment_layers;

#[test]
fn calculation_retention_honors_the_full_settings_share_before_and_after_display_warmup() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let renderers = Arc::new(DisplayFixture::for_device(&device));
    let mut editor = Editor::state();
    editor.document.thumbnails.processed.gpu =
        Some(ThumbnailGpu::fixture(&device, &queue, &renderers));
    editor.source_services = Some(crate::editor::source::Services::fixture(
        source_loading::SourceLoader::new(),
        &device,
        &queue,
        &renderers,
    ));
    editor.memory_pressure = memory::Pressure::Normal;
    let limits = cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 768 << 20,
    };
    editor.set_cache_limits(limits);
    let display = renderers.warmup(&queue);
    assert!(!display.is_ready());
    assert_eq!(
        renderers.evaluation().cache_policy().generated_bytes,
        limits.gpu_bytes
    );
    let renderer = renderers.get(&device, &queue).unwrap();
    assert_eq!(
        renderer.evaluation.cache_policy().generated_bytes,
        limits.gpu_bytes
    );
    let changed = cache_limits::CacheLimits {
        gpu_bytes: 512 << 20,
        ..limits
    };
    editor.set_cache_limits(changed);
    assert_eq!(
        renderer.evaluation.cache_policy().generated_bytes,
        changed.gpu_bytes
    );
    assert!(Arc::ptr_eq(&renderer.drt, &display.ready().unwrap()));
    for (pressure, bytes) in [
        (memory::Pressure::Warning, changed.gpu_bytes / 2),
        (memory::Pressure::Critical, 0),
    ] {
        editor.memory_pressure = pressure;
        editor.apply_cache_budgets();
        assert_eq!(renderer.evaluation.cache_policy().generated_bytes, bytes);
        assert_eq!(editor.cache_limits(), changed);
        editor.memory_pressure = memory::Pressure::Normal;
        editor.apply_cache_budgets();
        assert_eq!(
            renderer.evaluation.cache_policy().generated_bytes,
            changed.gpu_bytes
        );
    }
    editor.set_cache_limits(cache_limits::CacheLimits {
        gpu_bytes: 0,
        ..changed
    });
    assert_eq!(renderer.evaluation.cache_policy().generated_bytes, 0);
}

#[test]
fn retained_cards_reduce_calculation_space_and_release_restores_admission_without_revoking_leases()
{
    use crate::evaluation::{ImageValue as StoredImage, RetainedKey};

    pollster::block_on(async {
        let (device, queue, _) = crate::photographic::test_support::render_context();
        let renderers = Arc::new(DisplayFixture::for_device(&device));
        let mut editor = Editor::state();
        *editor.document = super::tests::fixture();
        editor.document.thumbnails.processed.gpu =
            Some(ThumbnailGpu::fixture(&device, &queue, &renderers));
        editor.source_services = Some(crate::editor::source::Services::fixture(
            source_loading::SourceLoader::new(),
            &device,
            &queue,
            &renderers,
        ));
        editor.memory_pressure = memory::Pressure::Normal;
        let limits = cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 4 << 20,
        };
        editor.set_cache_limits(limits);
        let renderer = renderers.get(&device, &queue).unwrap();
        let image = Arc::new(
            CameraCalculation::new_shared(
                renderer.evaluation().clone(),
                renderer.looks().clone(),
                renderer.drt(OutputTarget::DisplayP3),
                [256, 256],
                &vec![[0; 4]; 256 * 256],
                glam::DMat3::IDENTITY,
                None,
            )
            .await
            .unwrap(),
        );
        let store = renderer.evaluation.materializations();
        store.set_test_pressure(crate::sys::MemoryPressure::Normal);
        let bytes = limits.gpu_bytes;
        let key = RetainedKey::new(("calculation sharing card allowance", bytes));
        let produce = || {
            let device = device.clone();
            let store = store.clone();
            let key = key.clone();
            async move {
                store
                    .obtain(key, Arc::new(bytes), bytes, move || async move {
                        Ok(StoredImage::new(device.create_buffer(
                            &wgpu::BufferDescriptor {
                                label: None,
                                size: bytes,
                                usage: wgpu::BufferUsages::STORAGE,
                                mapped_at_creation: false,
                            },
                        )))
                    })
                    .await
                    .unwrap()
            }
        };
        drop(produce().await);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_some()
        );

        let live = produce().await;
        let id = editor.document.project.order[0];
        let card_key = super::tests::key(&editor.document, id);
        editor
            .document
            .thumbnails
            .processed
            .cache
            .insert(card_key, Ok(Product::camera(image.clone())));
        editor.apply_cache_budgets();
        let card_bytes = editor.document.thumbnails.processed.cache.measured_bytes() as u64;
        assert!(card_bytes >= 256 * 256 * 8 && card_bytes < limits.gpu_bytes);
        assert_eq!(
            renderer.evaluation.cache_policy().generated_bytes + card_bytes,
            limits.gpu_bytes,
            "actual card storage shares the chosen allowance with calculations"
        );
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_some()
        );
        drop(live);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_none(),
            "an oversized calculation survives only while a consumer owns it"
        );

        editor
            .document
            .thumbnails
            .processed
            .cache
            .retain(|_, _| false);
        editor.apply_cache_budgets();
        assert_eq!(
            editor.document.thumbnails.processed.cache.measured_bytes(),
            0
        );
        assert_eq!(
            renderer.evaluation.cache_policy().generated_bytes,
            limits.gpu_bytes
        );
        assert_eq!(
            image.texture().linear.width(),
            256,
            "released optional ownership does not revoke the card consumer"
        );
        drop(produce().await);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_some(),
            "releasing the card restores actual calculation admission"
        );
        assert_eq!(editor.cache_limits(), limits);
    });
}

#[test]
fn gpu_retention_settings_include_calculation_values_without_withdrawing_live_owners() {
    use crate::evaluation::{ImageValue as StoredImage, RetainedKey};
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderers = Arc::new(DisplayFixture::for_device(&device));
        let mut thumbnails = Thumbnails::default();
        thumbnails.processed.gpu = Some(ThumbnailGpu::fixture(&device, &queue, &renderers));
        let limits = cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 8 << 20,
        };
        // Bind preferences before lazy renderer initialization as the editor does.
        thumbnails.set_limits(limits);
        let renderer = renderers.get(&device, &queue).unwrap();
        let store = renderer.evaluation.materializations();
        store.set_test_pressure(crate::sys::MemoryPressure::Normal);
        let bytes = 2 << 20;
        let key = RetainedKey::new(("zero-filled storage", bytes));
        let produce = || {
            let device = device.clone();
            let store = store.clone();
            let key = key.clone();
            async move {
                store
                    .obtain(key, Arc::new(bytes), bytes, move || async move {
                        Ok(StoredImage::new(device.create_buffer(
                            &wgpu::BufferDescriptor {
                                label: None,
                                size: bytes,
                                usage: wgpu::BufferUsages::STORAGE,
                                mapped_at_creation: false,
                            },
                        )))
                    })
                    .await
                    .unwrap()
            }
        };
        assert_eq!(renderer.evaluation.cache_policy().generated_bytes, 8 << 20);
        drop(produce().await);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_some(),
            "nonzero optional space must actually retain a completed value"
        );

        let live = produce().await;
        thumbnails.set_limits(cache_limits::CacheLimits {
            gpu_bytes: 1 << 20,
            ..limits
        });
        assert_eq!(renderer.evaluation.cache_policy().generated_bytes, 1 << 20);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_some()
        );
        drop(live);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_none(),
            "reducing optional space evicts values once their consumer releases them"
        );

        let live = produce().await;
        thumbnails.set_limits(cache_limits::CacheLimits {
            gpu_bytes: 0,
            ..limits
        });
        assert_eq!(renderer.evaluation.cache_policy().generated_bytes, 0);
        assert_eq!(renderer.evaluation.retained_bytes(), 0);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_some(),
            "a consumer still owns its value at zero optional retention"
        );
        drop(live);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_none()
        );

        thumbnails.set_limits(limits);
        drop(produce().await);
        assert!(
            store
                .find_ready(&key, |size: &u64| *size == bytes)
                .is_some(),
            "restoring optional space must readmit regenerated values"
        );

        for pressure in [
            crate::sys::MemoryPressure::Warning,
            crate::sys::MemoryPressure::Critical,
        ] {
            let live = produce().await;
            store.set_test_pressure(pressure);
            assert_eq!(renderer.evaluation.cache_policy().generated_bytes, 8 << 20);
            assert_eq!(renderer.evaluation.retained_bytes(), 0);
            assert!(
                store
                    .find_ready(&key, |size: &u64| *size == bytes)
                    .is_some()
            );
            drop(live);
            assert!(
                store
                    .find_ready(&key, |size: &u64| *size == bytes)
                    .is_none()
            );
            drop(produce().await);
            assert!(
                store
                    .find_ready(&key, |size: &u64| *size == bytes)
                    .is_none(),
                "pressure suspends optional admission without changing the chosen budget"
            );
            store.set_test_pressure(crate::sys::MemoryPressure::Normal);
            drop(produce().await);
            assert!(
                store
                    .find_ready(&key, |size: &u64| *size == bytes)
                    .is_some()
            );
        }
    });
}

#[cfg(feature = "ocio-reference")]
#[test]
#[ignore = "read-only local RAW/Metal corrected affine shared-renderer integration"]
fn corrected_affine_refinement_matches_scalar_coverage() {
    use crate::{
        crop::Crop,
        frame_raster::FrameRaster,
        geometry::{Flips, FramePoint, PhotoOrientation, QuarterTurns, RollOrientation},
        ocio::CpuRenderer,
        photographic::stages::flat_field::GpuFlatField,
    };
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let scan = DevelopedSource::open(&PathBuf::from("samples/DSC04416.ARW"), None).unwrap();
        let a = scan.area();
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [a.x, a.y, a.width, a.height],
                [2, 2],
                vec![
                    DVec3::new(0.9, 1., 0.95),
                    DVec3::new(1.2, 1.1, 1.),
                    DVec3::new(1., 1.2, 0.9),
                    DVec3::new(1.3, 1.15, 1.1),
                ],
            )
            .unwrap(),
        );
        let scan_field = Some(field.clone());
        let gpu_field = Arc::new(GpuFlatField::new(&device, field).unwrap());
        let calibration = (Calibration {
            dmin: DVec3::new(0.28, 0.23, 0.25),
            dmax: DVec3::new(0.01, 0.005, 0.001),
        })
        .validate()
        .unwrap();
        let roll = RollSettings::default();
        let photo = AdjustmentLayerSettings::default();
        let pipeline = crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
            crate::adjustment_layers::AdjustmentLayer::global(photo),
        ])
        .and_then(|layers| {
            crate::adjustment_layers::AdjustmentLayerPipeline::new(
                calibration,
                roll,
                layers,
                scan.camera_to_ap1(),
            )
        })
        .unwrap();
        let parameters = crate::photographic::test_inputs::AuthoredPhotograph::new(
            &device.limits(),
            calibration,
            roll,
            crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![]).unwrap(),
            scan.camera_to_ap1(),
            scan.area(),
        )
        .unwrap();
        let renderer = DisplayFixture::for_device(&device)
            .get(&device, &queue)
            .unwrap();
        let generation = AtomicU64::new(0);
        for angle in [-23.7_f64, 31.2] {
            let composition = Composition::with_crop(
                a,
                RollOrientation {
                    turns: QuarterTurns::One,
                    horizontal: true,
                    ..Default::default()
                },
                PhotoOrientation {
                    flips: Flips {
                        vertical: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(Crop {
                    center: [1200.25, 1200.75],
                    size: [1100, 300],
                    angle: angle.to_radians(),
                }),
            )
            .unwrap();
            let frame = FrameRaster::new(
                composition,
                FramePoint([0., 0.]),
                FramePoint(composition.size().map(f64::from)),
                [13, 9],
            )
            .unwrap();
            let bounds = frame.bounds().unwrap();
            assert!(
                bounds.width > 1024 && bounds.height > 256,
                "must exercise tile seams"
            );
            let view = ViewRequest {
                area: bounds,
                output: frame.output,
                frame: Some(frame),
            };
            let mut working = Vec::new();
            for y in bounds.y..bounds.y + bounds.height {
                for x in bounds.x..bounds.x + bounds.width {
                    working.push(
                        pipeline
                            .apply(
                                crate::flat_field::sample_camera_light(
                                    &scan,
                                    scan_field.as_deref(),
                                    [x, y],
                                )
                                .unwrap(),
                                [x, y],
                            )
                            .unwrap()
                            .rgb,
                    );
                }
            }
            for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                let image = crate::refinement::refine(
                    &renderer,
                    &device,
                    &queue,
                    (&scan, Some(gpu_field.clone()), None),
                    parameters.clone(),
                    target,
                    (&generation, 0),
                    view,
                )
                .unwrap()
                .unwrap();
                let bytes = pixels(&device, &queue, &image);
                let actual: &[[f32; 4]] = bytemuck::cast_slice(&bytes);
                let scalar = CpuRenderer::new(target).unwrap().render(&working).unwrap();
                let mut worst = 0_f64;
                for y in 0..frame.output[1] {
                    for x in 0..frame.output[0] {
                        let coverage = frame.footprint([x, y]).unwrap();
                        let mut expected = DVec3::ZERO;
                        for ([sx, sy], weight) in coverage.pixels(bounds).unwrap() {
                            expected += scalar
                                [((sy - bounds.y) * bounds.width + sx - bounds.x) as usize]
                                .as_dvec3()
                                * weight
                                / coverage.area();
                        }
                        for c in 0..3 {
                            let error = (f64::from(actual[(y * frame.output[0] + x) as usize][c])
                                - expected[c])
                                .abs();
                            worst = worst.max(error);
                            assert!(
                                error < 2e-5,
                                "target={target:?} angle={angle} pixel={x},{y} channel={c} error={error}"
                            );
                        }
                    }
                }
                assert!(
                    crate::refinement::refine(
                        &renderer,
                        &device,
                        &queue,
                        (&scan, Some(gpu_field.clone()), None),
                        parameters.clone(),
                        target,
                        (&generation, 1),
                        view
                    )
                    .unwrap()
                    .is_none()
                );
                let inconsistent = ViewRequest {
                    output: [12, 9],
                    ..view
                };
                assert!(
                    crate::refinement::refine(
                        &renderer,
                        &device,
                        &queue,
                        (&scan, Some(gpu_field.clone()), None),
                        parameters.clone(),
                        target,
                        (&generation, 0),
                        inconsistent
                    )
                    .is_err()
                );
                println!(
                    "affine_refinement_integration angle={angle} target={target:?} worst_absolute_error={worst:.9e}"
                );
            }
        }
    });
}

#[test]
fn authored_prewarm_reuses_selected_processing_scopes_and_disk_thumbnail() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderers = Arc::new(DisplayFixture::for_device(&device));
        renderers.warmup(&queue).start();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw");
        let paths = [
            "patches.dng",
            "illuminated-patches.dng",
            "roll-0.dng",
            "roll-1.dng",
        ]
        .map(|name| root.join(name));
        let mut document = Document::default();
        document.import(&paths).unwrap();
        let source = document.project.source(document.project.order[2]).unwrap();
        let (ready, scan) = prepare_source(
            &renderers,
            &device,
            &queue,
            paths[2].clone(),
            document.project.acquisition_wb(),
            Some(source),
            None,
        )
        .unwrap();
        assert!(ready.thumbnail.is_some());
        let directory = tempfile::tempdir().unwrap();
        let mut seeded = Thumbnails::with_disk(
            device.clone(),
            queue.clone(),
            renderers.clone(),
            Some(disk::DiskCache::at(directory.path().into())),
        );
        let (file, proxy) = ready.thumbnail.clone().unwrap();
        seeded.seed(source, file.clone(), proxy);
        let key = tests::key(&document, document.project.order[2]);
        let _ = file;

        let image = ready.proxy.image(OutputTarget::DisplayP3).unwrap();
        let parameters = crate::photographic::test_inputs::AuthoredPhotograph::new(
            &device.limits(),
            Calibration {
                dmin: DVec3::new(0.28, 0.23, 0.25),
                dmax: DVec3::new(0.01, 0.005, 0.001),
            },
            RollSettings::default(),
            crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![]).unwrap(),
            scan.camera_to_ap1(),
            scan.area(),
        )
        .unwrap();
        let composition = Composition::with_crop(
            ready.area,
            document.project.orientation,
            source.orientation,
            source.crop,
        )
        .unwrap();
        let scope_frame = crate::frame_raster::FrameRaster::new(
            composition,
            crate::geometry::FramePoint([0., 0.]),
            crate::geometry::FramePoint(composition.size().map(f64::from)),
            [
                image.texture().linear.width(),
                image.texture().linear.height(),
            ],
        )
        .unwrap();
        let settings = crate::scopes::Settings {
            target: OutputTarget::DisplayP3,
            ..Default::default()
        };
        let gpu = Arc::new(crate::gpu_scopes::GpuScopes::new(&device).await.unwrap());
        let scope = crate::gpu_scopes::ScopePaint::with_processing(
            gpu.clone(),
            image.clone(),
            parameters.clone(),
            scope_frame,
            settings,
            egui::Context::default(),
        )
        .unwrap();
        let job = tests::service_job(
            &seeded,
            key.clone(),
            paths[2].clone(),
            source.clone(),
            None,
            true,
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        scope.prepare_frame(&device, &mut encoder);
        assert!(
            !image
                .prepare_processing(&device, &mut encoder, &parameters)
                .unwrap()
        );
        queue.submit([encoder.finish()]);
        tests::complete_service_request(&mut seeded, &document, job);
        assert_eq!(seeded.ready_count(&document, OutputTarget::DisplayP3), 1);
        wait(&device, &queue);
        assert_eq!(
            gpu.status_processing(&image, &parameters, scope_frame, settings),
            Some(Ok(()))
        );
        let sample_count =
            crate::gpu_scopes::testing::sample_count(&device, &queue, &gpu, settings.plot);
        assert_eq!(
            sample_count,
            image.texture().linear.width() * image.texture().linear.height()
        );
        assert_eq!(gpu.reduction_count(), 1);
        let mut restarted = Thumbnails::with_disk(
            device.clone(),
            queue.clone(),
            renderers,
            Some(disk::DiskCache::at(directory.path().into())),
        );
        let job = tests::service_job(
            &restarted,
            key,
            paths[2].clone(),
            source.clone(),
            None,
            true,
        );
        tests::complete_service_request(&mut restarted, &document, job);
        assert_eq!(restarted.ready_count(&document, OutputTarget::DisplayP3), 1);
        let mut encoder = device.create_command_encoder(&Default::default());
        scope.prepare_frame(&device, &mut encoder);
        assert!(
            !image
                .prepare_processing(&device, &mut encoder, &parameters)
                .unwrap()
        );
        queue.submit([encoder.finish()]);
        wait(&device, &queue);
        assert_eq!(gpu.reduction_count(), 1);
        assert_eq!(
            gpu.status_processing(&image, &parameters, scope_frame, settings),
            Some(Ok(()))
        );
        println!(
            "prewarm_scope_thumbnail_integration reductions=1 samples={sample_count} selected_processing_reused=true"
        );
    });
}

#[test]
fn authored_project_relative_locator_develops_a_cold_thumbnail() {
    pollster::block_on(async {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("inputs")).unwrap();
        std::fs::create_dir(directory.path().join("grades")).unwrap();
        let input =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng");
        std::fs::copy(input, directory.path().join("inputs/scan.dng")).unwrap();
        let mut document = Document::default();
        document.path = Some(directory.path().join("grades/project.json"));
        document
            .import(&[directory.path().join("inputs/scan.dng")])
            .unwrap();
        let id = document.project.order[0];
        document.project.source_mut(id).unwrap().path = "../inputs/scan.dng".into();
        let source = document.project.source(id).unwrap().clone();
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut thumbnails = Thumbnails::with_disk(
            device.clone(),
            queue,
            Arc::new(DisplayFixture::for_device(&device)),
            Some(disk::DiskCache::at(directory.path().join("cache"))),
        );
        let key = tests::key(&document, id);
        let job = tests::service_job(
            &thumbnails,
            key,
            document.source_path(id).unwrap(),
            source,
            None,
            true,
        );
        tests::complete_service_request(&mut thumbnails, &document, job);
        assert_eq!(
            thumbnails.ready_count(&document, OutputTarget::DisplayP3),
            1
        );
    });
}

fn wait(device: &wgpu::Device, queue: &crate::gpu::submission::Queue) {
    let submission = queue.submit([]);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .unwrap();
}

#[cfg(feature = "ocio-reference")]
fn pixels(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    image: &DisplayTexture,
) -> Vec<u8> {
    let [width, height] = image.size();
    let row = (width * 16).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("performance comparison"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        image.linear.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        image.linear.size(),
    );
    queue.submit([encoder.finish()]);
    let (send, receive) = mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            send.send(result).unwrap();
        });
    wait(device, queue);
    receive.recv().unwrap().unwrap();
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    mapped
        .chunks(row as usize)
        .flat_map(|line| line[..width as usize * 16].iter().copied())
        .collect()
}
