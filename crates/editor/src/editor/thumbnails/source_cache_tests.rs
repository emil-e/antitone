use super::*;
use crate::editor::source::provider_fixture::ProviderFixture;
use crate::raw_fixture;
use crate::source::SourceKey;

const BUDGET: u64 = 8 << 20;

fn document(path: &std::path::Path) -> super::document_scope::DocumentScope {
    let mut document = Document::default();
    let development = crate::photo_acquisition::development_request(&document.project.input);
    let (source, _) = document::open_source(path, development).unwrap();
    document.register_resolved(source).unwrap();
    let document: super::document_scope::DocumentScope = document.into();
    document.cache.set_budget(BUDGET);
    document
}

fn wb(document: &Document) -> Option<[f64; 4]> {
    document.project.acquisition_wb()
}

fn codes(scan: &DevelopedSource) -> Vec<[f32; 4]> {
    let image = scan.camera_image().unwrap();
    (0..image.height)
        .flat_map(|y| (0..image.width).map(move |x| (x, y)))
        .map(|(x, y)| image.pixel_samples(x, y).unwrap())
        .collect()
}

fn key(document: &Document) -> SourceKey {
    let id = document.project.sources[0].id;
    document.source_key(id).unwrap()
}

async fn gpu() -> (wgpu::Device, crate::gpu::submission::Queue) {
    let instance = crate::gpu::instance();
    let adapter = instance.request_adapter(&Default::default()).await.unwrap();
    crate::gpu::submission::request_device(&adapter, &Default::default())
        .await
        .unwrap()
}

fn prepare(
    document: &Document,
    cache: &Arc<crate::source::SourceCache>,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    renderers: &crate::editor::display::DisplayFixture,
) -> (Ready, Arc<DevelopedSource>) {
    let id = document.project.sources[0].id;
    let path = document.source_path(id).unwrap();
    let expected = document.project.source(id).unwrap();
    let wb = wb(document);
    let file = document.file_key(&path);
    prepare_source_cached(
        renderers,
        device,
        queue,
        path,
        wb,
        Some(expected),
        None,
        Some((cache, file)),
    )
    .unwrap()
}

#[test]
fn discarding_a_candidate_snapshot_keeps_the_scope_cache_and_live_pixels() {
    let file = raw_fixture::bayer_dng();
    let document = document(file.path());
    let key = key(&document);
    let scan = DevelopedSource::open(file.path(), wb(&document)).unwrap();
    document
        .cache
        .publish_source(key.clone(), scan.clone())
        .unwrap();
    let before = document.cache.charges();
    let candidate = document.capture();
    drop(candidate);

    assert_eq!(document.cache.charges(), before);
    let consumer = document.cache.get(&key).unwrap();
    assert!(Arc::ptr_eq(&consumer, &scan));
    assert_eq!(codes(&consumer), codes(&scan));
}

#[test]
fn same_document_install_keeps_protected_proxies_at_zero_optional_budget() {
    let file = raw_fixture::bayer_dng();
    let mut document = document(file.path());
    document.cache.set_budget(0);
    let cache = document.cache.clone();
    let key = key(&document);
    let scan = DevelopedSource::open(file.path(), wb(&document)).unwrap();
    let proxy = Arc::new(crate::scan::CameraPixels::from_source(&scan).unwrap());
    cache.publish_source(key.clone(), scan.clone()).unwrap();
    cache.protect_proxies(vec![key.clone()]);
    cache.publish_proxy(key.clone(), proxy.clone()).unwrap();
    document.install(document.capture());
    assert!(Arc::ptr_eq(&document.cache, &cache));

    assert_eq!(cache.charges().retained, 0);
    assert_eq!(cache.protected_bytes(), proxy.retained_bytes());
    assert!(Arc::ptr_eq(&cache.get_proxy(&key).unwrap(), &proxy));
    assert!(Arc::ptr_eq(&cache.get(&key).unwrap(), &scan));
}

#[test]
fn foreground_and_candidate_reads_share_the_scope_cache() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let document = document(file.path());
        let (device, queue) = gpu().await;
        let renderers = crate::editor::display::DisplayFixture::for_device(&device);
        let (first, scan) = prepare(&document, &document.cache, &device, &queue, &renderers);
        let (_, warm) = prepare(&document, &document.cache, &device, &queue, &renderers);
        assert!(Arc::ptr_eq(&scan, &warm));
        assert_eq!(codes(&scan), codes(&warm));
        assert_eq!(
            *first.white_balance(),
            document.project.acquisition_wb().unwrap()
        );
        let before = document.cache.charges();
        let candidate = document.capture();
        let (_, borrowed) = prepare(&candidate, &document.cache, &device, &queue, &renderers);
        assert!(Arc::ptr_eq(&scan, &borrowed));

        assert_eq!(document.cache.charges(), before);
        drop(candidate);
        assert!(document.cache.get(&key(&document)).is_some());
    });
}

#[test]
fn cpu_only_proper_work_persists_disk_at_zero_limits_then_materializes_on_demand() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let document = document(file.path());
        let directory = tempfile::tempdir().unwrap();
        let disk = disk::DiskCache::at(directory.path().to_owned());
        let (device, queue) = gpu().await;
        let mut thumbnails = Thumbnails::with_disk(
            device.clone(),
            queue,
            Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
            Some(disk::DiskCache::at(directory.path().to_owned())),
        );
        thumbnails.apply_test_budgets(memory::CacheBudgets::new(
            cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            },
            memory::Pressure::Normal,
        ));
        thumbnails = thumbnails.with_sources(document.cache.clone());
        let id = document.project.sources[0].id;
        let source = document.project.source(id).unwrap();
        let path = document.source_path(id).unwrap();
        let image_key = thumbnails::ImageKey {
            source: thumbnails::SourceKey::new(
                source,
                thumbnails::FileKey::new(&path),
                crate::photo_acquisition::development_request(&document.project.input).mode,
                &document.development_metadata,
            ),
            target: OutputTarget::DisplayP3,
            recipe: Ok(None),
        };
        let scan = DevelopedSource::open(&path, wb(&document)).unwrap();
        let seed = Arc::new(crate::scan::CameraPixels::from_source(&scan).unwrap());
        thumbnails.seed(
            document.source_key(id).unwrap().development(),
            thumbnails::FileKey::new(&path),
            seed.clone(),
        );
        assert!(
            !thumbnails
                .processed
                .attempted_sources
                .contains(&image_key.source),
            "a seed is not yet a durable completed attempt"
        );
        thumbnails.release_selected();
        let job = tests::service_job(
            &thumbnails,
            image_key.clone(),
            path.clone(),
            source.clone(),
            false,
        );
        tests::complete_service_request(&mut thumbnails, &document, job);
        assert!(thumbnails.processed.pending.is_none());
        assert!(
            thumbnails
                .processed
                .attempted_sources
                .contains(&image_key.source)
        );
        assert!(thumbnails.processed.cache.entries.is_empty());
        assert_eq!(document.cache.charges().retained, 0);
        assert_eq!(document.cache.protected_bytes(), 0);
        assert!(disk.load(&image_key.source).unwrap().is_some());
        drop(seed);
        thumbnails.processed.cache.protect(vec![image_key.clone()]);
        document.cache.protect_proxies(vec![key(&document)]);
        let job = tests::service_job(&thumbnails, image_key.clone(), path, source.clone(), true);
        tests::complete_service_request(&mut thumbnails, &document, job);
        assert!(thumbnails.processed.pending.is_none());
        assert!(thumbnails.processed.cache.get(&image_key).unwrap().is_ok());
        assert_eq!(document.cache.charges().retained, 0);
        assert!(document.cache.protected_bytes() > 0);
    });
}

#[test]
fn background_native_by_product_is_a_foreground_hit_under_the_shared_cpu_limit() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let document = document(file.path());
        let (device, queue) = gpu().await;
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let mut thumbnails =
            Thumbnails::with_disk(device.clone(), queue.clone(), renderers.clone(), None);
        thumbnails.apply_test_budgets(memory::CacheBudgets::new(
            cache_limits::CacheLimits {
                cpu_bytes: BUDGET,
                gpu_bytes: 0,
            },
            memory::Pressure::Normal,
        ));
        thumbnails = thumbnails.with_sources(document.cache.clone());
        let id = document.project.sources[0].id;
        let source = document.project.source(id).unwrap();
        let path = document.source_path(id).unwrap();
        let image_key = thumbnails::ImageKey {
            source: thumbnails::SourceKey::new(
                source,
                thumbnails::FileKey::new(&path),
                crate::photo_acquisition::development_request(&document.project.input).mode,
                &document.development_metadata,
            ),
            target: OutputTarget::DisplayP3,
            recipe: Ok(None),
        };
        // Exercise the same serial worker and publication path used by filmstrip demand.
        let job = tests::service_job(&thumbnails, image_key, path, source.clone(), true);
        let outcome = tests::run_service_request(&thumbnails, job).unwrap();
        assert!(outcome.image.unwrap().is_some());
        let native = document.cache.get(&key(&document)).unwrap();
        assert!(document.cache.get_proxy(&key(&document)).is_some());
        assert!(document.cache.charges().retained <= BUDGET);
        let (_, foreground) = prepare(&document, &document.cache, &device, &queue, &renderers);
        assert!(Arc::ptr_eq(&native, &foreground));
        document.cache.set_budget(0);
        assert_eq!(document.cache.charges().retained, 0);
        assert!(Arc::ptr_eq(
            &document.cache.get(&key(&document)).unwrap(),
            &foreground
        ));
    });
}

#[test]
fn cancelled_gpu_ticket_keeps_proper_disk_demand_during_foreground_acquisition() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let document = document(file.path());
        document.cache.set_budget(0);
        let developments = source_loading::SourceLoader::new();
        let (provider, held) = ProviderFixture::holding_after_acquisition(
            developments.provider(None),
            |_, priority| priority == source_loading::Priority::Visible,
        );
        let (device, queue) = gpu().await;
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let directory = tempfile::tempdir().unwrap();
        let disk = disk::DiskCache::at(directory.path().to_owned());
        let mut thumbnails = Thumbnails::with_provider(
            &device,
            &queue,
            &renderers,
            Some(disk::DiskCache::at(directory.path().to_owned())),
            provider,
        );
        thumbnails.apply_test_budgets(memory::CacheBudgets::new(
            cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            },
            memory::Pressure::Normal,
        ));
        thumbnails = thumbnails.with_sources(document.cache.clone());
        let id = document.project.sources[0].id;
        let path = document.source_path(id).unwrap();
        let expected = document.project.source(id).unwrap();
        let key = ImageKey {
            source: thumbnails::SourceKey::new(
                expected,
                FileKey::new(&path),
                crate::photo_acquisition::development_request(&document.project.input).mode,
                &document.development_metadata,
            ),
            target: OutputTarget::Srgb,
            recipe: Ok(None),
        };
        let job = tests::service_job(
            &thumbnails,
            key.clone(),
            path.clone(),
            expected.clone(),
            true,
        );
        crate::application::test_support::with_application(Vec::new(), |app| {
            let _task = tests::start_service_request(&thumbnails, job, &app.access());
            let background = held.wait_in(app, Duration::from_secs(5));
            assert_eq!(background.key, key.source.store_key().unwrap());
            thumbnails.processed.cancel();
            let cache = &document.cache;
            let file = document.file_key(&path);
            let white_balance = wb(&document);
            std::thread::scope(|scope| {
                let foreground = scope.spawn(|| {
                    prepare_source_scheduled(
                        &renderers,
                        &device,
                        &queue,
                        path.clone(),
                        white_balance,
                        Some(expected),
                        None,
                        Some((cache, file.clone())),
                        &developments,
                        &|| false,
                    )
                });
                let (_, scan) = foreground.join().unwrap().unwrap();
                assert!(!background.is_retired());
                assert!(background.resume());
                let expected_proxy = Proxy::from_source(&scan).unwrap();
                app.run_until(Duration::from_secs(5), |results| !results.is_empty());
                let completed = app.update(|results| results.pop().unwrap()).unwrap();
                assert!(completed.proper);
                assert!(completed.image.unwrap().is_none());
                let actual = disk.load(&key.source).unwrap().unwrap();
                assert_eq!(actual.dimensions(), expected_proxy.dimensions());
                assert_eq!(actual.pixels(), expected_proxy.pixels());
                assert_eq!(document.cache.charges().retained, 0);
            });
        });
    });
}

#[test]
fn newly_visible_thumbnail_can_finish_before_an_older_eager_acquisition() {
    pollster::block_on(async {
        let a = raw_fixture::bayer_dng();
        let b = raw_fixture::bayer_dng();
        let mut document = document(a.path());
        let development = crate::photo_acquisition::development_request(&document.project.input);
        let (record, _) = document::open_source(b.path(), development).unwrap();
        document.register_resolved(record).unwrap();
        document.cache.set_budget(0);
        let path_a = document
            .source_path(document.project.sources[0].id)
            .unwrap();
        let path_b = document
            .source_path(document.project.sources[1].id)
            .unwrap();
        let developments = source_loading::SourceLoader::new();
        let (provider, held) = ProviderFixture::holding(developments.provider(None), |_, _| true);
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let mut thumbnails = Thumbnails::with_provider(
            &device,
            &queue,
            &crate::editor::display::DisplayFixture::for_device(&device),
            Some(disk::DiskCache::at(directory.path().to_owned())),
            provider,
        );
        thumbnails.apply_test_budgets(memory::CacheBudgets::new(
            cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            },
            memory::Pressure::Normal,
        ));
        thumbnails = thumbnails.with_sources(document.cache.clone());
        let image_key = |index: usize| {
            let source = &document.project.sources[index];
            let path = document.source_path(source.id).unwrap();
            ImageKey {
                source: thumbnails::SourceKey::new(
                    source,
                    FileKey::new(&path),
                    crate::photo_acquisition::development_request(&document.project.input).mode,
                    &document.development_metadata,
                ),
                target: OutputTarget::Srgb,
                recipe: Ok(None),
            }
        };
        let job = tests::service_job(
            &thumbnails,
            image_key(0),
            path_a.clone(),
            document
                .project
                .source(document.project.sources[0].id)
                .unwrap()
                .clone(),
            false,
        );
        crate::application::test_support::with_application(Vec::new(), |app| {
            let _eager = tests::start_service_request(&thumbnails, job, &app.access());
            let background = held.wait_in(app, Duration::from_secs(5));
            assert_eq!(background.priority, source_loading::Priority::Eager);
            assert_eq!(background.key.path(), path_a);
            thumbnails.processed.cancel();
            let job = tests::service_job(
                &thumbnails,
                image_key(1),
                path_b.clone(),
                document
                    .project
                    .source(document.project.sources[1].id)
                    .unwrap()
                    .clone(),
                true,
            );
            let _visible = tests::start_service_request(&thumbnails, job, &app.access());
            let foreground = held.wait_in(app, Duration::from_secs(5));
            assert_eq!(foreground.priority, source_loading::Priority::Visible);
            assert_eq!(foreground.key.path(), path_b);
            assert!(
                !background.is_retired(),
                "retiring the GPU ticket preserves eager disk work"
            );
            assert!(foreground.resume());
            app.run_until(Duration::from_secs(15), |results| results.len() == 1);
            let visible = app.update(|results| results.pop().unwrap().unwrap());
            assert_eq!(visible.key, image_key(1));
            assert!(visible.proper && visible.image.unwrap().is_some());
            assert!(background.resume());
            app.run_until(Duration::from_secs(15), |results| results.len() == 1);
            let eager = app.update(|results| results.pop().unwrap().unwrap());
            assert_eq!(eager.key, image_key(0));
            assert!(eager.proper && eager.image.unwrap().is_none());
        });
    });
}

#[test]
fn acquisition_requests_resolve_registered_headers_and_defer_new_sources_to_stage_policy() {
    let file = raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
    let mut editor = Editor::state();
    editor.document.import(&[file.path().into()]).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let fresh = directory.path().join("new-reference.dng");
    std::fs::copy(file.path(), &fresh).unwrap();
    let provider = source_loading::SourceLoader::new().provider(None);
    let as_shot = DevelopedSource::open(&fresh, None).unwrap().white_balance();
    assert_ne!(as_shot, crate::source::UNITY_WB);
    for digital in [false, true] {
        if digital {
            editor.document.project.input = crate::processing::InputSettings::Digital {};
        }
        for request in [
            editor.reference_preview_input(fresh.clone()),
            editor.reference_request(fresh.clone()),
        ] {
            assert!(request.source.development().is_none());
            let actual = pollster::block_on(
                request
                    .source
                    .source(provider.as_ref(), source_loading::Priority::Foreground),
            )
            .unwrap();
            assert_eq!(
                actual.developed().white_balance(),
                if digital {
                    as_shot
                } else {
                    crate::source::UNITY_WB
                },
            );
        }
        for request in [
            editor.reference_preview_input(file.path().to_owned()),
            editor.reference_request(file.path().to_owned()),
        ] {
            let development = request.source.development().expect("registered photo");
            assert_eq!(
                development.mode(),
                if digital {
                    crate::source::DevelopmentWhiteBalance::AsShot
                } else {
                    crate::source::DevelopmentWhiteBalance::Unity
                }
            );
            if digital {
                assert!(
                    development.resolved().is_err(),
                    "capture does not pre-resolve a new interpretation"
                );
            } else {
                assert_eq!(
                    development.resolved().unwrap().white_balance,
                    crate::source::UNITY_WB
                );
            }
        }
    }
}

#[test]
fn registered_flat_reference_carries_its_document_native_reuse_key() {
    let file = raw_fixture::bayer_dng();
    let document = document(file.path());
    let mut editor = Editor::state();
    let expected_key = key(&document);
    let scan = DevelopedSource::open(file.path(), wb(&document)).unwrap();
    document
        .cache
        .publish_source(expected_key.clone(), scan.clone())
        .unwrap();
    editor.document = document;
    editor.developments = Some(source_loading::SourceLoader::new());
    let request = editor.reference_preview_input(file.path().to_owned());
    assert_eq!(request.source.cached_key().unwrap(), expected_key);
    let sources = request
        .sources
        .as_ref()
        .expect("registered reference has an acquisition provider");
    let reused = pollster::block_on(
        request
            .source
            .source(sources.as_ref(), source_loading::Priority::Foreground),
    )
    .unwrap();
    assert!(Arc::ptr_eq(&reused.developed().clone(), &scan));
}

#[test]
fn source_readiness_leaves_support_lazy_and_explicit_service_preserves_exact_samples() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let document = document(file.path());
        let (device, queue) = gpu().await;
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let (_, reference) = prepare(&document, &document.cache, &device, &queue, &renderers);
        let expected = crate::flat_field::reference::suggest_region(&reference).unwrap();
        let before = codes(&reference);
        let scheduler = source_loading::SourceLoader::new();
        let services = source::Services::fixture(scheduler.clone(), &device, &queue, &renderers);
        let id = document.project.sources[0].id;
        let ready = services
            .prepare(
                source::Request {
                    source: document.source_input(id).unwrap(),
                    correction: Default::default(),
                    sources: Some(scheduler.provider(Some(document.cache.clone()))),
                },
                crate::cancellation::Cancellation::default(),
            )
            .await
            .unwrap();
        let support = crate::background::run(move |_| {
            crate::flat_field::reference::suggest_region(&ready.developed)
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            support, expected,
            "service extraction must preserve the existing exact estimator result"
        );
        assert_eq!(codes(&reference), before);
        scheduler.close();
    });
}
