use super::*;
use crate::capture::CaptureKey;
use crate::editor::{
    source::provider_fixture::ProviderFixture,
    tests::{camera_proxy, fixture_evaluation, fixture_gpu},
};
use crate::raw_fixture;
use futures_util::FutureExt;

const BUDGET: u64 = 8 << 20;

fn document(path: &std::path::Path) -> super::document_scope::DocumentScope {
    let mut document = Document::default();
    document.import(&[path.into()]).unwrap();
    let document: super::document_scope::DocumentScope = document.into();
    document.cache.set_budget(BUDGET);
    document
}

fn assert_authored_mosaic(scan: &LoadedCapture) {
    let crate::raw::capture::Samples::Mosaic { sites, .. } = scan.raw().samples() else {
        panic!("expected the authored Bayer mosaic");
    };
    let side = raw_fixture::SIDE as usize;
    assert_eq!(sites.len(), side * side);
    for (index, &site) in sites.iter().enumerate() {
        let (x, y) = (index % side, index / side);
        let expected = match (x % 2, y % 2) {
            (0, 0) => 8000,
            (1, 1) => 24000,
            _ => 16000,
        };
        assert_eq!(site, expected, "site {x}, {y}");
    }
}

fn key(document: &Document) -> CaptureKey {
    let id = document.project.photos[0].id;
    document.capture_key(id).unwrap()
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
    cache: &Arc<crate::capture::PixelCache>,
) -> (NativePhoto, Arc<LoadedCapture>) {
    let id = document.project.photos[0].id;
    let ready = prepare_photo(
        document,
        id,
        &capture_loading::CaptureLoader::new(),
        Some(cache.clone()),
    );
    let scan = single_capture(&ready.capture).clone();
    (ready, scan)
}

#[test]
fn discarding_a_candidate_snapshot_keeps_the_scope_cache_and_live_pixels() {
    let file = raw_fixture::bayer_dng();
    let scope = document(file.path());
    let document = scope.accepted();
    let key = key(&document);
    let scan = LoadedCapture::open(file.path()).unwrap();
    scope
        .cache
        .publish_capture(key.clone(), scan.clone())
        .unwrap();
    let before = scope.cache.charges();
    let candidate = scope.capture();
    drop(candidate);

    assert_eq!(scope.cache.charges(), before);
    let consumer = scope.cache.get(&key).unwrap();
    assert!(Arc::ptr_eq(&consumer, &scan));
    assert_authored_mosaic(&consumer);
}

#[test]
fn same_document_install_preserves_live_leases_at_zero_optional_budget() {
    let file = raw_fixture::bayer_dng();
    let mut scope = document(file.path());
    let document = scope.accepted();
    scope.cache.set_budget(0);
    let cache = scope.cache.clone();
    let key = key(&document);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let proxy = Arc::new(camera_proxy(&scan));
    cache.publish_capture(key.clone(), scan.clone()).unwrap();
    cache.publish_proxy(key.clone(), proxy.clone()).unwrap();
    scope.install(scope.capture());
    assert!(Arc::ptr_eq(&scope.cache, &cache));

    assert_eq!(cache.charges().retained, 0);
    assert_eq!(
        cache.charges().leased_only,
        proxy.retained_bytes() + scan.retained_bytes()
    );
    assert!(Arc::ptr_eq(&cache.get_proxy(&key).unwrap(), &proxy));
    assert!(Arc::ptr_eq(&cache.get(&key).unwrap(), &scan));
}

#[test]
fn visible_card_supplies_the_same_upload_to_selection_without_cpu_or_disk_retention() {
    use crate::{
        application::test_support::with_application,
        editor::{canvas::preview::Display, editing::session::Editing, viewer::Browser},
    };

    let file = raw_fixture::bayer_dng();
    let mut document = Document::default();
    document.import(&[file.path().into()]).unwrap();
    let editing = Editing::new(document).unwrap();
    let document = editing.accepted();
    let id = document.project.photos[0].id;
    let native = document.capture_key(id).unwrap();
    let key = tests::key(&document, id);
    let (device, queue) = pollster::block_on(gpu());
    let renderer = crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue);
    let loader = capture_loading::CaptureLoader::new();
    let cache = Arc::new(crate::capture::PixelCache::new(0));
    let acquisition = Acquisition::new(loader.provider(None), cache.clone(), None);
    let mut thumbnails = ThumbnailImages::new(renderer.clone(), acquisition.clone(), 0);
    thumbnails.processed.protect_images(vec![key.clone()]);
    let job = tests::service_job(key.clone(), file.path().into(), true);
    tests::complete_service_request(&mut thumbnails, &document, job);
    let upload = {
        let card = thumbnails.processed.image(&key).unwrap().unwrap();
        let Product::Camera(image) = card.product.as_ref() else {
            panic!("expected an inspection card")
        };
        Arc::downgrade(image.capture_proxy().unwrap())
    };
    assert!(cache.get_proxy(&native).is_none());
    assert!(cache.get(&native).is_none());
    let mut viewer = Browser::new(
        editing.writer(),
        Display::new(renderer).photo_preview(),
        Some(acquisition.clone()),
    );
    with_application((), |app| {
        viewer
            .select(id, &app.access().executor(), |_| {
                panic!("selection must not wait for native pixels")
            })
            .unwrap();
        let selected = viewer.pending_proxy().expect("same-pass selection");
        assert!(Arc::ptr_eq(&selected, &upload.upgrade().unwrap()));
        assert!(cache.get_proxy(&native).is_none());
        drop(selected);
        drop(thumbnails);
        assert!(upload.upgrade().is_some(), "the visit owns its own handle");
        viewer.reset(None);
        assert!(upload.upgrade().is_none(), "the provider is not an owner");
    });
    loader.close();
}

#[test]
fn a_pending_disk_lookup_and_a_visible_card_own_independent_uploads() {
    use crate::{
        application::test_support::with_application,
        editor::{canvas::preview::Display, editing::session::Editing, viewer::Browser},
    };

    let a = raw_fixture::bayer_dng();
    let b = raw_fixture::bayer_dng_with_rgb([24000, 16000, 8000]);
    let mut document = Document::default();
    document
        .import(&[a.path().into(), b.path().into()])
        .unwrap();
    let selected = document.project.photos[0].id;
    let visible = document.project.photos[1].id;
    let selected_key = document.capture_key(selected).unwrap();
    let visible_key = document.capture_key(visible).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let disk = disk::DiskCache::at(directory.path().into());
    let pixels = camera_proxy(&LoadedCapture::open(a.path()).unwrap());
    disk.store(&selected_key, &pixels).unwrap();
    drop(pixels);
    let (device, queue) = pollster::block_on(gpu());
    let renderer = crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue);
    let loader = capture_loading::CaptureLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let cache = Arc::new(crate::capture::PixelCache::new(0));
    let acquisition = Acquisition::new(provider, cache.clone(), Some(disk));
    let mut thumbnails = ThumbnailImages::new(renderer.clone(), acquisition.clone(), 0);
    let editing = Editing::new(document).unwrap();
    let document = editing.accepted();
    let mut viewer = Browser::new(
        editing.writer(),
        Display::new(renderer.clone()).photo_preview(),
        Some(acquisition.clone()),
    );
    let samples = Arc::new(camera_proxy(&LoadedCapture::open(b.path()).unwrap()));
    with_application((), |app| {
        let pause = crate::background::testing::pause();
        viewer
            .select(selected, &app.access().executor(), |_| {
                panic!("retired native request")
            })
            .unwrap();
        let native = control.wait_in(app, Duration::from_secs(10));
        assert_eq!(viewer.lookup_finished(), Some(false));
        let key = tests::key(&document, visible);
        thumbnails.processed.protect_images(vec![key.clone()]);

        cache
            .publish_proxy(visible_key.clone(), samples.clone())
            .unwrap();
        drop(pause);
        let job = tests::service_job(key.clone(), b.path().into(), true);
        tests::complete_service_request(&mut thumbnails, &document, job);
        drop(samples);
        let image = thumbnails.processed.image(&key).unwrap().unwrap();
        let Product::Camera(image) = image.product.as_ref() else {
            panic!("expected inspection")
        };
        let card = image.capture_proxy().unwrap();
        app.run_until(Duration::from_secs(10), |_| {
            viewer.pending_proxy().is_some()
        });
        let selected_upload = Arc::downgrade(&viewer.pending_proxy().unwrap());
        assert!(!card.same_source(&selected_upload.upgrade().unwrap()));
        assert!(cache.get_proxy(&selected_key).is_none());
        assert!(cache.get_proxy(&visible_key).is_none());
        viewer.reset(None);
        app.run_until(Duration::from_secs(10), |_| native.is_retired());
        assert!(selected_upload.upgrade().is_none());
        let again = acquisition
            .proxies
            .cached(&renderer, &visible_key)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&again, card));
    });
}

#[test]
fn foreground_and_candidate_reads_share_the_scope_cache() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let scope = document(file.path());
        let document = scope.accepted();
        let (first, scan) = prepare(&document, &scope.cache);
        let (_, warm) = prepare(&document, &scope.cache);
        assert!(Arc::ptr_eq(&scan, &warm));
        assert_authored_mosaic(&warm);
        assert!(first.key.matches(&first.capture));
        let before = scope.cache.charges();
        let candidate = scope.capture();
        let (_, borrowed) = prepare(&candidate, &scope.cache);
        assert!(Arc::ptr_eq(&scan, &borrowed));

        assert_eq!(scope.cache.charges(), before);
        drop(candidate);
        assert!(scope.cache.get(&key(&document)).is_some());
    });
}

#[test]
fn samples_only_work_persists_disk_at_zero_limits_then_materializes_on_demand() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let scope = document(file.path());
        let document = scope.accepted();
        let directory = tempfile::tempdir().unwrap();
        let disk = disk::DiskCache::at(directory.path().to_owned());
        let (device, queue) = gpu().await;
        let mut thumbnails = ThumbnailImages::with_disk(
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
        thumbnails = thumbnails.with_captures(scope.cache.clone());
        let id = document.project.photos[0].id;
        let source = document.project.photo(id).unwrap();
        let path = document.capture_path(id).unwrap();
        let image_key = thumbnails::ImageKey {
            source: thumbnails::ThumbnailSourceKey::for_document(source, &document),
            target: OutputTarget::DisplayP3,
            version: Version::Camera,
        };
        let scan = LoadedCapture::open(&path).unwrap();
        let seed = Arc::new(camera_proxy(&scan));
        thumbnails.seed(
            document.capture_key(id).unwrap().info(),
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
        thumbnails.release_seed();
        let job = tests::service_job(image_key.clone(), path.clone(), false);
        tests::complete_service_request(&mut thumbnails, &document, job);
        assert!(thumbnails.processed.pending.is_none());
        assert!(
            thumbnails
                .processed
                .attempted_sources
                .contains(&image_key.source)
        );
        assert!(thumbnails.processed.cache.entries.is_empty());
        assert_eq!(scope.cache.charges().retained, 0);
        assert!(
            scope.cache.get_proxy(&key(&document)).is_some(),
            "the seed is still leased"
        );
        assert!(
            disk.load(&image_key.source.store_key().unwrap())
                .unwrap()
                .is_some()
        );
        drop(seed);
        thumbnails.processed.cache.protect(vec![image_key.clone()]);
        let job = tests::service_job(image_key.clone(), path, true);
        tests::complete_service_request(&mut thumbnails, &document, job);
        assert!(thumbnails.processed.pending.is_none());
        assert!(thumbnails.processed.cache.get(&image_key).unwrap().is_ok());
        assert_eq!(scope.cache.charges().retained, 0);
        assert!(scope.cache.get_proxy(&key(&document)).is_none());
    });
}

#[test]
fn background_native_by_product_is_a_foreground_hit_under_the_shared_cpu_limit() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let scope = document(file.path());
        let document = scope.accepted();
        let (device, queue) = gpu().await;
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let mut thumbnails =
            ThumbnailImages::with_disk(device.clone(), queue.clone(), renderers.clone(), None);
        thumbnails.apply_test_budgets(memory::CacheBudgets::new(
            cache_limits::CacheLimits {
                cpu_bytes: BUDGET,
                gpu_bytes: 0,
            },
            memory::Pressure::Normal,
        ));
        thumbnails = thumbnails.with_captures(scope.cache.clone());
        let id = document.project.photos[0].id;
        let source = document.project.photo(id).unwrap();
        let path = document.capture_path(id).unwrap();
        let image_key = thumbnails::ImageKey {
            source: thumbnails::ThumbnailSourceKey::for_document(source, &document),
            target: OutputTarget::DisplayP3,
            version: Version::Camera,
        };
        // Exercise the same serial worker and publication path used by filmstrip demand.
        let job = tests::service_job(image_key, path, true);
        let outcome = tests::run_service_request(&thumbnails, job).unwrap();
        assert!(outcome.image.unwrap().is_some());
        let native = scope.cache.get(&key(&document)).unwrap();
        assert!(scope.cache.get_proxy(&key(&document)).is_some());
        assert!(scope.cache.charges().retained <= BUDGET);
        let (_, foreground) = prepare(&document, &scope.cache);
        assert!(Arc::ptr_eq(&native, &foreground));
        scope.cache.set_budget(0);
        assert_eq!(scope.cache.charges().retained, 0);
        assert!(Arc::ptr_eq(
            &scope.cache.get(&key(&document)).unwrap(),
            &foreground
        ));
    });
}

#[test]
fn cancelled_gpu_ticket_keeps_proper_disk_demand_during_foreground_acquisition() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let scope = document(file.path());
        let document = scope.accepted();
        scope.cache.set_budget(0);
        let loader = capture_loading::CaptureLoader::new();
        let (provider, held) =
            ProviderFixture::holding_after_acquisition(loader.provider(None), |_, priority| {
                priority == capture_loading::Priority::Visible
            });
        let (device, queue) = gpu().await;
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let directory = tempfile::tempdir().unwrap();
        let disk = disk::DiskCache::at(directory.path().to_owned());
        let mut thumbnails = ThumbnailImages::with_provider(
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
        thumbnails = thumbnails.with_captures(scope.cache.clone());
        let id = document.project.photos[0].id;
        let path = document.capture_path(id).unwrap();
        let expected = document.project.photo(id).unwrap();
        let key = ImageKey {
            source: thumbnails::ThumbnailSourceKey::for_document(expected, &document),
            target: OutputTarget::Srgb,
            version: Version::Camera,
        };
        let job = tests::service_job(key.clone(), path.clone(), true);
        thumbnails.processed.pending = Some((job.ticket.clone(), job.key.clone()));
        crate::application::test_support::with_application(Vec::new(), |app| {
            let _task = tests::start_service_request(&thumbnails, job, &app.access());
            let background = held.wait_in(app, Duration::from_secs(5));
            assert_eq!(background.key, key.source.store_key().unwrap());
            thumbnails.processed.cancel();
            let load =
                source::acquire(&document, id, loader.provider(Some(scope.cache.clone()))).unwrap();
            std::thread::scope(|threads| {
                let foreground = threads.spawn(|| pollster::block_on(load).unwrap());
                let scan = foreground.join().unwrap().capture;
                assert!(!background.is_retired());
                assert!(background.resume());
                let expected_proxy = camera_proxy(&scan);
                app.run_until(Duration::from_secs(5), |results| !results.is_empty());
                let completed = app.update(|results| results.pop().unwrap()).unwrap();
                assert!(completed.proper);
                assert!(completed.image.unwrap().is_none());
                let actual = disk
                    .load(&key.source.store_key().unwrap())
                    .unwrap()
                    .unwrap();
                assert_eq!(actual.dimensions(), expected_proxy.dimensions());
                assert_eq!(actual.encoded(), expected_proxy.encoded());
                assert_eq!(scope.cache.charges().retained, 0);
            });
        });
    });
}

#[test]
fn newly_visible_thumbnail_can_finish_before_an_older_eager_acquisition() {
    pollster::block_on(async {
        let a = raw_fixture::bayer_dng();
        let b = raw_fixture::bayer_dng();
        let mut scope = document(a.path());
        scope.fixture().import(&[b.path().into()]).unwrap();
        let document = scope.accepted();
        scope.cache.set_budget(0);
        let path_a = document
            .capture_path(document.project.photos[0].id)
            .unwrap();
        let path_b = document
            .capture_path(document.project.photos[1].id)
            .unwrap();
        let loader = capture_loading::CaptureLoader::new();
        let (provider, held) = ProviderFixture::holding(loader.provider(None), |_, _| true);
        let (device, queue) = gpu().await;
        let directory = tempfile::tempdir().unwrap();
        let mut thumbnails = ThumbnailImages::with_provider(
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
        thumbnails = thumbnails.with_captures(scope.cache.clone());
        let image_key = |index: usize| {
            let source = &document.project.photos[index];
            ImageKey {
                source: thumbnails::ThumbnailSourceKey::for_document(source, &document),
                target: OutputTarget::Srgb,
                version: Version::Camera,
            }
        };
        let job = tests::service_job(image_key(0), path_a.clone(), false);
        thumbnails.processed.pending = Some((job.ticket.clone(), job.key.clone()));
        crate::application::test_support::with_application(Vec::new(), |app| {
            let _eager = tests::start_service_request(&thumbnails, job, &app.access());
            let background = held.wait_in(app, Duration::from_secs(5));
            assert_eq!(background.priority, capture_loading::Priority::Eager);
            assert_eq!(background.key.path(), path_a);
            thumbnails.processed.cancel();
            let job = tests::service_job(image_key(1), path_b.clone(), true);
            let _visible = tests::start_service_request(&thumbnails, job, &app.access());
            let foreground = held.wait_in(app, Duration::from_secs(5));
            assert_eq!(foreground.priority, capture_loading::Priority::Visible);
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
fn support_measured_after_native_acquisition_preserves_exact_samples() {
    pollster::block_on(async {
        let file = raw_fixture::bayer_dng();
        let scope = document(file.path());
        let document = scope.accepted();
        let (_, reference) = prepare(&document, &scope.cache);
        let measure = |source: &LoadedCapture| {
            crate::flat_field::reference::suggest_from_light(
                fixture_evaluation(),
                &fixture_gpu().1,
                crate::photographic::camera::camera_source(source)?,
                source.info().transforms.unity,
                || false,
            )
        };
        let expected = measure(&reference).unwrap();
        assert_authored_mosaic(&reference);
        let scheduler = capture_loading::CaptureLoader::new();
        let id = document.project.photos[0].id;
        let acquired =
            source::acquire(&document, id, scheduler.provider(Some(scope.cache.clone())))
                .unwrap()
                .await
                .unwrap();
        let support = crate::background::run(move |_| measure(single_capture(&acquired.capture)))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            support, expected,
            "sharing the native source must preserve the support estimate"
        );
        assert_authored_mosaic(&reference);
        scheduler.close();
    });
}
