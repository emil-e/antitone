use super::*;
use crate::editor::display::DisplayFixture;

#[test]
fn calculation_retention_honors_the_settings_before_and_after_display_setup() {
    let (device, queue) = super::recipe_tests::gpu();
    let renderers = Arc::new(DisplayFixture::for_device(&device));
    let mut editor = Editor::state();
    editor.document.thumbnails.processed.gpu =
        Some(thumbnail_renderer(&device, &queue, &renderers));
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
    let display = renderers.renderer(&queue);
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
    assert!(Arc::ptr_eq(&renderer.drt, &display.targets().unwrap()));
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
        let (device, queue) = super::recipe_tests::gpu();
        let renderers = Arc::new(DisplayFixture::for_device(&device));
        let mut editor = Editor::state();
        *editor.document = super::tests::fixture();
        editor.document.thumbnails.processed.gpu =
            Some(thumbnail_renderer(&device, &queue, &renderers));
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
        let completed = produce().await;
        let retained = Arc::downgrade(&completed.image);
        drop(completed);
        assert!(retained.upgrade().is_some());

        let live = produce().await;
        let retained = Arc::downgrade(&live.image);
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
        assert!(retained.upgrade().is_some());
        drop(live);
        assert!(
            retained.upgrade().is_none(),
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
        let completed = produce().await;
        let retained = Arc::downgrade(&completed.image);
        drop(completed);
        assert!(
            retained.upgrade().is_some(),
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
        let mut thumbnails =
            Thumbnails::with_disk(device.clone(), queue.clone(), renderers.clone(), None);
        let limits = cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 8 << 20,
        };
        // Bind preferences before lazy renderer initialization as the editor does.
        thumbnails.set_limits(limits);
        let renderer = renderers.get(&device, &queue).unwrap();
        let store = renderer.evaluation.materializations();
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
        let completed = produce().await;
        let retained = Arc::downgrade(&completed.image);
        drop(completed);
        assert!(
            retained.upgrade().is_some(),
            "nonzero optional space must actually retain a completed value"
        );

        let live = produce().await;
        let retained = Arc::downgrade(&live.image);
        thumbnails.set_limits(cache_limits::CacheLimits {
            gpu_bytes: 1 << 20,
            ..limits
        });
        assert_eq!(renderer.evaluation.cache_policy().generated_bytes, 1 << 20);
        assert!(retained.upgrade().is_some());
        drop(live);
        assert!(
            retained.upgrade().is_none(),
            "reducing optional space evicts values once their consumer releases them"
        );

        let live = produce().await;
        let retained = Arc::downgrade(&live.image);
        thumbnails.set_limits(cache_limits::CacheLimits {
            gpu_bytes: 0,
            ..limits
        });
        assert_eq!(renderer.evaluation.cache_policy().generated_bytes, 0);
        assert_eq!(renderer.evaluation.retained_bytes(), 0);
        assert!(
            retained.upgrade().is_some(),
            "a consumer still owns its value at zero optional retention"
        );
        drop(live);
        assert!(retained.upgrade().is_none());

        thumbnails.set_limits(limits);
        let completed = produce().await;
        let retained = Arc::downgrade(&completed.image);
        drop(completed);
        assert!(
            retained.upgrade().is_some(),
            "restoring optional space must readmit regenerated values"
        );

        for (pressure, budget) in [
            (memory::Pressure::Warning, limits.gpu_bytes / 2),
            (memory::Pressure::Critical, 0),
        ] {
            let live = produce().await;
            let retained = Arc::downgrade(&live.image);
            thumbnails.apply_test_budgets(memory::CacheBudgets::new(limits, pressure));
            assert_eq!(renderer.evaluation.cache_policy().generated_bytes, budget);
            assert_eq!(live.as_buffer().unwrap().size(), bytes);
            drop(live);
            assert_eq!(retained.upgrade().is_some(), budget >= bytes);
            thumbnails.set_limits(limits);
        }
    });
}

#[test]
fn authored_scopes_reuse_selected_processing_across_disk_thumbnail_requests() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderers = Arc::new(DisplayFixture::for_device(&device));
        let root =
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("tests/fixtures/raw");
        let paths = [
            "patches.dng",
            "illuminated-patches.dng",
            "roll-0.dng",
            "roll-1.dng",
        ]
        .map(|name| root.join(name));
        let mut document = Document::default();
        document.import(&paths).unwrap();
        document.project.set_dmin(Some([0.28, 0.23, 0.25]));
        document.project.set_dmax(Some([0.01, 0.005, 0.001]));
        let source = document.project.source(document.project.order[2]).unwrap();
        let (ready, _) = prepare_source(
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
        seeded.seed(source, file, proxy.clone());
        let key = tests::key(&document, source.id);

        let image = renderers
            .renderer(&queue)
            .resident_proxy(
                &proxy,
                source.development.active_area,
                OutputTarget::DisplayP3,
            )
            .unwrap();
        let photograph =
            PhotographRequest::Recipe(key.recipe.as_ref().unwrap().as_ref().unwrap().clone());
        let calculation = image.capture_calculation(&photograph, None).unwrap();
        let luts = photograph.luts();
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
        let scope = crate::paint::ScopePaint::with_calculation(
            gpu.clone(),
            image.clone(),
            (calculation.clone(), luts.clone()),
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
                .prepare_calculation(&device, &mut encoder, &calculation, luts)
                .unwrap()
        );
        queue.submit([encoder.finish()]);
        tests::complete_service_request(&mut seeded, &document, job);
        assert_eq!(seeded.ready_count(&document, OutputTarget::DisplayP3), 1);
        wait(&device, &queue);
        assert_eq!(
            gpu.status_calculation(&image, (&calculation, luts), scope_frame, settings),
            Some(Ok(()))
        );
        let pixels = crate::preview_readback::image_pixels(&device, &queue, image.texture());
        assert!(
            pixels
                .iter()
                .any(|pixel| pixel[3] == 1. && pixel[0] > 0.001)
        );

        assert!(
            disk::DiskCache::at(directory.path().into())
                .load(&key.source)
                .unwrap()
                .is_some()
        );
        let backend = source_loading::SourceLoader::new().provider(None);
        let provider = crate::editor::source::provider_fixture::ProviderFixture::observing(
            backend,
            |key, _| {
                panic!(
                    "a restarted thumbnail must use disk camera pixels: {:?}",
                    key.path()
                );
            },
        );
        let mut restarted = Thumbnails::with_provider(
            &device,
            &queue,
            &renderers,
            Some(disk::DiskCache::at(directory.path().into())),
            provider,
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
                .prepare_calculation(&device, &mut encoder, &calculation, luts)
                .unwrap()
        );
        queue.submit([encoder.finish()]);
        wait(&device, &queue);
        assert_eq!(
            gpu.status_calculation(&image, (&calculation, luts), scope_frame, settings),
            Some(Ok(()))
        );
        assert_eq!(
            crate::preview_readback::image_pixels(&device, &queue, image.texture()),
            pixels
        );
    });
}

#[test]
fn authored_project_relative_locator_develops_a_cold_thumbnail() {
    pollster::block_on(async {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir(directory.path().join("inputs")).unwrap();
        std::fs::create_dir(directory.path().join("grades")).unwrap();
        let input = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng");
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
