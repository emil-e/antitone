use super::*;
use crate::{
    self as source_loading, DevelopedSource, Development, Priority, SourceLoader, SourceProvider,
    loader::NativePhase, raw::fixture,
};
use std::sync::{
    Weak,
    atomic::{AtomicUsize, Ordering},
};

fn input() -> (
    crate::fixture_path::FixturePath,
    SourceKey,
    Arc<DevelopedSource>,
) {
    let file = fixture::bayer_dng();
    let source = DevelopedSource::open_fixture(file.path(), Some([1.; 4])).unwrap();
    let development =
        Development::from_developed(&source, crate::DevelopmentWhiteBalance::AsShot).unwrap();
    let key = SourceKey::new(file.path(), &development);
    (file, key, source)
}

fn proxy(name: &str) -> (SourceKey, Arc<CameraPixels>) {
    let path = std::path::Path::new(name);
    let matrix = glam::DMat3::IDENTITY;
    let development = Development::synthetic(
        crate::DevelopmentWhiteBalance::Unity,
        crate::UNITY_WB,
        [0, 0, 1, 1],
        matrix.to_cols_array_2d(),
    );
    let key = SourceKey::for_load(path, FileKey::from_locator(path), &development);
    let pixels = CameraPixels::from_cached([1, 1], vec![[1.; 4]], matrix).unwrap();
    (key, Arc::new(pixels))
}

#[test]
fn native_proxy_and_embedded_pixels_compete_in_one_lru() {
    let (_file, key, source) = input();
    let proxy = source.camera_proxy().unwrap();
    let preview = Arc::new(Preview::from_srgb(image::RgbImage::new(16, 8), 0));
    let native_bytes = source.retained_bytes().unwrap();
    let proxy_bytes = proxy.retained_bytes();
    let preview_bytes = preview.retained_bytes();
    let cache = PixelCache::new(native_bytes + proxy_bytes + preview_bytes - 1);

    cache.publish_source(key.clone(), source).unwrap();
    cache.publish_proxy(key.clone(), proxy).unwrap();
    assert_eq!(cache.charges().retained, native_bytes + proxy_bytes);
    assert!(cache.get(&key).is_some(), "refresh the native entry");
    cache.publish_preview(key.file().clone(), preview).unwrap();

    assert!(cache.get_proxy(&key).is_none());
    assert!(cache.get(&key).is_some());
    assert!(cache.get_preview(key.file()).is_some());
    assert_eq!(cache.charges().retained, native_bytes + preview_bytes);
}

#[test]
fn overlapping_proxy_guards_share_one_charge_until_the_last_guard_drops() {
    let cache = Arc::new(PixelCache::new(0));
    let (key, pixels) = proxy("overlap.raw");
    let bytes = pixels.retained_bytes();
    let first = cache.protect_proxies(vec![key.clone()]);
    cache.publish_proxy(key.clone(), pixels).unwrap();
    let second = cache.protect_proxies(vec![key.clone()]);
    assert_eq!(cache.protected_bytes(), bytes);
    assert_eq!(cache.charges(), Charges::default());

    drop(first);
    assert_eq!(cache.protected_bytes(), bytes);
    let lease = cache.get_proxy(&key).unwrap();
    drop(second);
    assert_eq!(cache.protected_bytes(), 0);
    assert_eq!(cache.charges().leased_only, bytes);
    drop(lease);
    assert!(cache.get_proxy(&key).is_none());
}

#[test]
fn dropping_a_group_releases_only_proxies_without_another_guard() {
    let cache = Arc::new(PixelCache::new(0));
    let (first, a) = proxy("first.raw");
    let (second, b) = proxy("second.raw");
    let bytes = b.retained_bytes();
    let total = a.retained_bytes() + bytes;
    let group = cache.protect_proxies(vec![first.clone(), second.clone()]);
    cache.publish_proxy(first.clone(), a).unwrap();
    cache.publish_proxy(second.clone(), b).unwrap();
    assert_eq!(cache.protected_bytes(), total);

    let individual = cache.protect_proxies(vec![second.clone()]);
    drop(group);
    assert!(cache.get_proxy(&first).is_none());
    assert_eq!(cache.protected_bytes(), bytes);
    assert!(cache.get_proxy(&second).is_some());

    cache.set_budget(bytes);
    assert!(cache.can_retain(bytes));
    drop(individual);
    assert_eq!(cache.protected_bytes(), 0);
    assert_eq!(cache.charges().retained, bytes);
    assert!(!cache.can_retain(1));
    cache.set_budget(0);
    assert!(cache.get_proxy(&second).is_none());
}

#[test]
fn protecting_a_just_resolved_key_keeps_its_live_proxy_after_handoff() {
    let cache = Arc::new(PixelCache::new(0));
    let (key, pixels) = proxy("just-inspected.raw");
    let bytes = pixels.retained_bytes();
    cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
    assert_eq!(cache.charges().leased_only, bytes);
    let guard = cache.protect_proxies(vec![key.clone()]);
    drop(pixels);
    assert_eq!(cache.charges(), Charges::default());
    assert_eq!(cache.protected_bytes(), bytes);
    drop(guard);
    assert!(cache.get_proxy(&key).is_none());
}

#[test]
fn a_proxy_guard_does_not_keep_its_cache_or_pixels_alive() {
    let cache = Arc::new(PixelCache::new(0));
    let owner = Arc::downgrade(&cache);
    let (key, pixels) = proxy("retired.raw");
    let weak = Arc::downgrade(&pixels);
    let guard = cache.protect_proxies(vec![key.clone()]);
    cache.publish_proxy(key, pixels).unwrap();
    assert!(weak.upgrade().is_some());
    drop(cache);
    assert!(owner.upgrade().is_none());
    assert!(weak.upgrade().is_none());
    drop(guard);
}

struct Existing {
    source: Weak<DevelopedSource>,
    calls: AtomicUsize,
    priorities: std::sync::Mutex<Vec<Priority>>,
}

impl Existing {
    fn new(source: &Arc<DevelopedSource>) -> Self {
        Self {
            source: Arc::downgrade(source),
            calls: AtomicUsize::new(0),
            priorities: Default::default(),
        }
    }
}

impl SourceProvider for Existing {
    fn load_source(&self, _: SourceKey, priority: Priority) -> crate::SourceFuture<'_> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.priorities.lock().unwrap().push(priority);
            self.source
                .upgrade()
                .ok_or(Error::Unavailable("fixture lease expired"))
        })
    }
}

#[test]
fn zero_retention_reuses_live_consumer_leases_without_owning_the_pixels() {
    let (_file, key, original) = input();
    let bytes = original.retained_bytes().unwrap();
    let weak = Arc::downgrade(&original);
    let store = Arc::new(PixelCache::new(0));
    let cache = store.clone();
    let provider = Arc::new(Existing::new(&original));
    futures_lite::future::block_on(async {
        let first = load(
            &cache,
            provider.clone(),
            key.clone(),
            source_loading::Priority::Eager,
        )
        .await
        .unwrap();
        assert!(Arc::ptr_eq(&first, &original));
        drop(original);
        let second = load(
            &cache,
            provider.clone(),
            key.clone(),
            source_loading::Priority::Foreground,
        )
        .await
        .unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert_eq!(*provider.priorities.lock().unwrap(), [Priority::Eager]);
        assert_eq!(
            store.charges(),
            Charges {
                retained: 0,
                leased_only: bytes
            }
        );
        drop(first);
        assert!(weak.upgrade().is_some());
        drop(second);
    });
    assert!(weak.upgrade().is_none());
    assert_eq!(store.charges(), Charges::default());
}

#[test]
fn cache_budget_owns_a_keepalive_after_consumers_finish() {
    let (_file, key, original) = input();
    let bytes = original.retained_bytes().unwrap();
    let weak = Arc::downgrade(&original);
    let store = Arc::new(PixelCache::new(bytes));
    let cache = store.clone();
    let provider = Arc::new(Existing::new(&original));
    futures_lite::future::block_on(async {
        let lease = load(
            &cache,
            provider.clone(),
            key.clone(),
            source_loading::Priority::Foreground,
        )
        .await
        .unwrap();
        drop(original);
        drop(lease);
        assert!(weak.upgrade().is_some());
        assert_eq!(
            store.charges(),
            Charges {
                retained: bytes,
                leased_only: 0
            }
        );
        let lease = load(
            &cache,
            provider.clone(),
            key,
            source_loading::Priority::Foreground,
        )
        .await
        .unwrap();
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        store.set_budget(0);
        assert_eq!(
            store.charges(),
            Charges {
                retained: 0,
                leased_only: bytes
            }
        );
        drop(lease);
    });
    assert!(weak.upgrade().is_none());
}

fn load(
    cache: &Arc<PixelCache>,
    backend: Arc<dyn SourceProvider>,
    key: SourceKey,
    priority: Priority,
) -> crate::SourceFuture<'static> {
    let provider = cache.provider(backend);
    Box::pin(async move { provider.load_source(key, priority).await })
}

#[test]
fn unpolled_acquisition_does_not_start_loading() {
    let (_file, key, source) = input();
    let cache = Arc::new(PixelCache::new(0));
    let provider = Arc::new(Existing::new(&source));
    drop(load(
        &cache,
        provider.clone(),
        key,
        source_loading::Priority::Foreground,
    ));
    assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
}

#[test]
fn concurrent_document_cache_misses_join_native_work_and_one_waiter_can_leave() {
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };
    let (_file, key, _original) = input();
    let (entered, starts) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let resume = Mutex::new(resume);
    let developments = Arc::new(AtomicUsize::new(0));
    let observed = developments.clone();
    let scheduler = source_loading::SourceLoader::new_observed(move |_, phase, _| {
        if matches!(phase, NativePhase::UnpackBegin) {
            entered.send(()).unwrap();
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        if matches!(phase, NativePhase::DevelopBegin) {
            observed.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    });
    let loader = scheduler.clone();
    let first_cache = Arc::new(PixelCache::new(0));
    let second_cache = Arc::new(PixelCache::new(0));
    futures_lite::future::block_on(async {
        let mut first = Box::pin(load(
            &first_cache,
            Arc::new(loader.clone()),
            key.clone(),
            source_loading::Priority::Foreground,
        ));
        assert!(futures_lite::future::poll_once(&mut first).await.is_none());
        blocking::unblock(move || starts.recv_timeout(Duration::from_secs(5)).unwrap()).await;
        let mut second = Box::pin(load(
            &second_cache,
            Arc::new(loader),
            key,
            source_loading::Priority::Foreground,
        ));
        let deadline = Instant::now() + Duration::from_secs(5);
        while scheduler.waiter_count() != 2 {
            assert!(Instant::now() < deadline, "matching requests did not join");
            assert!(futures_lite::future::poll_once(&mut second).await.is_none());
            futures_lite::future::yield_now().await;
        }
        drop(first);
        while scheduler.waiter_count() != 1 {
            assert!(
                Instant::now() < deadline,
                "departed waiter still owns its demand"
            );
            futures_lite::future::yield_now().await;
        }
        release.send(()).unwrap();
        let lease = second.await.unwrap();
        assert_eq!(developments.load(Ordering::Relaxed), 1);
        assert!(lease.camera_image().is_ok());
    });
}

#[test]
fn completed_native_result_is_reused_before_any_cache_wrapper_has_published_it() {
    use std::time::{Duration, Instant};
    let (_file, key, _original) = input();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let scheduler = source_loading::SourceLoader::new_observed(move |_, phase, _| {
        if matches!(phase, NativePhase::DevelopBegin) {
            observed.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    });
    let mut first =
        Box::pin(scheduler.load_source(key.clone(), source_loading::Priority::Foreground));
    let deadline = Instant::now() + Duration::from_secs(5);
    let produced = loop {
        if let Some(source) =
            futures_lite::future::block_on(futures_lite::future::poll_once(&mut first))
        {
            break source.unwrap();
        }
        assert!(Instant::now() < deadline, "native source did not complete");
        std::thread::sleep(Duration::from_millis(1));
    };
    drop(first);
    let weak = Arc::downgrade(&produced);
    let store = Arc::new(PixelCache::new(0));
    let provider: Arc<dyn SourceProvider> = Arc::new(scheduler);
    let cache = store;
    let lease = futures_lite::future::block_on(load(
        &cache,
        provider.clone(),
        key,
        source_loading::Priority::Foreground,
    ))
    .unwrap();
    assert!(Arc::ptr_eq(&lease, &produced));
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "publication handoff must not cause another development"
    );
    drop((produced, lease));
    assert!(
        weak.upgrade().is_none(),
        "loader discovery must not become optional strong retention"
    );
}

#[test]
fn native_loader_returns_the_requested_development_and_rejects_a_different_basis() {
    let (_file, key, source) = input();
    let loader = SourceLoader::for_tests();
    let lease = futures_lite::future::block_on(
        loader.load_source(key.clone(), source_loading::Priority::Foreground),
    )
    .unwrap();
    assert!(key.matches(&lease));
    assert_eq!(
        lease.camera_image().unwrap().pixel_samples(16, 16).unwrap(),
        source
            .camera_image()
            .unwrap()
            .pixel_samples(16, 16)
            .unwrap()
    );
    let mut different = key.development().clone();
    different.camera_to_ap1[0][0] *= 1.01;
    let wrong = SourceKey::new(key.path(), &different);
    assert!(matches!(
        futures_lite::future::block_on(
            loader.load_source(wrong, source_loading::Priority::Foreground)
        ),
        Err(Error::Acquisition(_))
    ));
}
