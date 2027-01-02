use super::*;
use crate::{
    self as capture_loading, CaptureInfo, CaptureLoader, CaptureProvider, LoadedCapture, Priority,
    raw_fixture as fixture,
};
use std::sync::{
    Weak,
    atomic::{AtomicUsize, Ordering},
};

fn input() -> (
    crate::fixture_path::FixturePath,
    CaptureKey,
    Arc<LoadedCapture>,
) {
    let file = fixture::bayer_dng();
    let source = LoadedCapture::open(file.path()).unwrap();
    let key = CaptureKey::new(file.path(), &source.info());
    (file, key, source)
}

fn proxy(name: &str) -> (CaptureKey, Arc<CaptureProxy>) {
    let path = std::path::Path::new(name);
    let matrix = glam::DMat3::IDENTITY;
    let info = CaptureInfo::synthetic([0, 0, 1, 1], matrix.to_cols_array_2d());
    let key = CaptureKey::new(path, &info);
    let pixels = CaptureProxy::from_cached([1, 1], vec![[1.; 4]], matrix).unwrap();
    (key, Arc::new(pixels))
}

#[test]
fn native_proxy_and_embedded_pixels_compete_in_one_lru() {
    let (_file, key, source) = input();
    let proxy = Arc::new(crate::pixels::fixture_proxy(source.clone()).unwrap());
    let preview = Arc::new(Preview::from_srgb(image::RgbImage::new(16, 8), 0));
    let native_bytes = source.retained_bytes();
    let proxy_bytes = proxy.retained_bytes();
    let preview_bytes = preview.retained_bytes();
    let cache = PixelCache::new(native_bytes + proxy_bytes + preview_bytes - 1);

    cache.publish_capture(key.clone(), source).unwrap();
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
fn extending_live_leases_neither_reserves_idle_pixels_nor_promotes_them_in_the_lru() {
    let (_file, key, source) = input();
    let proxy = Arc::new(crate::pixels::fixture_proxy(source.clone()).unwrap());
    let cache = PixelCache::new(source.retained_bytes() + proxy.retained_bytes());
    let source = cache.publish_capture(key.clone(), source).unwrap();
    cache.publish_proxy(key.clone(), proxy).unwrap();
    let lease = cache.leased(&key).unwrap();
    assert!(Arc::ptr_eq(&lease, &source));
    drop((source, lease));
    assert!(cache.leased(&key).is_none());
    cache.set_budget(cache.charges().retained - 1);
    assert!(cache.get(&key).is_none());
    assert!(cache.get_proxy(&key).is_some());
}

#[test]
fn zero_budget_shares_one_proxy_until_the_last_lease_drops() {
    let cache = PixelCache::new(0);
    let (key, first) = proxy("overlap.raw");
    let bytes = first.retained_bytes();
    cache.publish_proxy(key.clone(), first.clone()).unwrap();

    let (_, duplicate) = proxy("overlap.raw");
    let unused = Arc::downgrade(&duplicate);
    let second = cache.publish_proxy(key.clone(), duplicate).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(unused.upgrade().is_none());
    assert_eq!(
        cache.charges(),
        Charges {
            retained: 0,
            leased_only: bytes,
        }
    );

    drop(first);
    assert!(Arc::ptr_eq(&cache.get_proxy(&key).unwrap(), &second));
    let pixels = Arc::downgrade(&second);
    drop(second);
    assert!(pixels.upgrade().is_none());
    assert!(cache.get_proxy(&key).is_none());
    assert_eq!(cache.charges(), Charges::default());
}

#[test]
fn a_live_proxy_rejoins_the_lru_on_demand_when_it_fits() {
    let (key, pixels) = proxy("leased.raw");
    let bytes = pixels.retained_bytes();
    let cache = PixelCache::new(bytes - 1);
    cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
    assert!(Arc::ptr_eq(&cache.get_proxy(&key).unwrap(), &pixels));
    assert_eq!(cache.charges().leased_only, bytes);

    cache.set_budget(bytes);
    assert!(cache.can_retain(bytes));
    assert!(Arc::ptr_eq(&cache.get_proxy(&key).unwrap(), &pixels));
    drop(pixels);
    assert_eq!(
        cache.charges(),
        Charges {
            retained: bytes,
            leased_only: 0,
        }
    );
    assert!(!cache.can_retain(1));

    cache.set_budget(0);
    assert!(cache.get_proxy(&key).is_none());
}

#[test]
fn trimming_skips_weak_leases_and_releases_all_unleased_proxies() {
    let (first, active) = proxy("first.raw");
    let (second, idle) = proxy("second.raw");
    let (third, latest) = proxy("third.raw");
    let budget = idle.retained_bytes() + latest.retained_bytes();
    let cache = PixelCache::new(budget);
    cache.publish_proxy(first.clone(), active.clone()).unwrap();
    cache.publish_proxy(second.clone(), idle).unwrap();
    cache.publish_proxy(third.clone(), latest).unwrap();
    assert_eq!(
        cache.charges(),
        Charges {
            retained: budget,
            leased_only: active.retained_bytes(),
        }
    );

    cache.set_budget(0);
    assert!(cache.get_proxy(&second).is_none());
    assert!(cache.get_proxy(&third).is_none());
    assert!(Arc::ptr_eq(&cache.get_proxy(&first).unwrap(), &active));
    assert_eq!(cache.charges().retained, 0);
}

#[test]
fn accounting_rejects_reweighting_and_overflow_including_leased_storage() {
    let store = PixelCache::new(u64::MAX);
    let (_file, key, first) = input();
    let (_other_file, other, second) = input();
    let publish = |key: CaptureKey, source: Arc<LoadedCapture>, bytes| {
        store.publish_resource(
            ResourceKey::Capture(Box::new(key)),
            Owned::Native(source),
            bytes,
        )
    };
    assert!(publish(key.clone(), first.clone(), 0).is_err());
    publish(key.clone(), first.clone(), u64::MAX).unwrap();
    assert!(publish(key, first.clone(), 1).is_err());
    store.set_budget(0);
    assert!(matches!(
        publish(other.clone(), second.clone(), 1),
        Err(Error::NumericalOverflow)
    ));
    assert_eq!(
        store.charges(),
        Charges {
            retained: 0,
            leased_only: u64::MAX
        }
    );
    drop(first);
    assert_eq!(store.charges(), Charges::default());
    publish(other, second, 1).unwrap();
    assert_eq!(store.charges(), Charges::default());
}

struct Existing {
    source: Weak<LoadedCapture>,
    calls: AtomicUsize,
    priorities: std::sync::Mutex<Vec<Priority>>,
}

impl Existing {
    fn new(source: &Arc<LoadedCapture>) -> Self {
        Self {
            source: Arc::downgrade(source),
            calls: AtomicUsize::new(0),
            priorities: Default::default(),
        }
    }
}

impl CaptureProvider for Existing {
    fn load_capture(&self, _: CaptureKey, priority: Priority) -> crate::CaptureFuture<'_> {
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
    let bytes = original.retained_bytes();
    let weak = Arc::downgrade(&original);
    let store = Arc::new(PixelCache::new(0));
    let cache = store.clone();
    let provider = Arc::new(Existing::new(&original));
    futures_lite::future::block_on(async {
        let first = load(
            &cache,
            provider.clone(),
            key.clone(),
            capture_loading::Priority::Eager,
        )
        .await
        .unwrap();
        assert!(Arc::ptr_eq(&first, &original));
        drop(original);
        let second = load(
            &cache,
            provider.clone(),
            key.clone(),
            capture_loading::Priority::Foreground,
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
    let bytes = original.retained_bytes();
    let weak = Arc::downgrade(&original);
    let store = Arc::new(PixelCache::new(bytes));
    let cache = store.clone();
    let provider = Arc::new(Existing::new(&original));
    futures_lite::future::block_on(async {
        let lease = load(
            &cache,
            provider.clone(),
            key.clone(),
            capture_loading::Priority::Foreground,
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
            capture_loading::Priority::Foreground,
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
    backend: Arc<dyn CaptureProvider>,
    key: CaptureKey,
    priority: Priority,
) -> crate::CaptureFuture<'static> {
    let provider = cache.provider(backend);
    Box::pin(async move { provider.load_capture(key, priority).await })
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
        capture_loading::Priority::Foreground,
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
    let decodes = Arc::new(AtomicUsize::new(0));
    let observed = decodes.clone();
    let scheduler = capture_loading::CaptureLoader::new_observed(move |_, _| {
        {
            entered.send(()).unwrap();
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        observed.fetch_add(1, Ordering::Relaxed);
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
            capture_loading::Priority::Foreground,
        ));
        assert!(futures_lite::future::poll_once(&mut first).await.is_none());
        blocking::unblock(move || starts.recv_timeout(Duration::from_secs(5)).unwrap()).await;
        let mut second = Box::pin(load(
            &second_cache,
            Arc::new(loader),
            key,
            capture_loading::Priority::Foreground,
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
        assert_eq!(decodes.load(Ordering::Relaxed), 1);
        assert_eq!(lease.raw().header().geometry.raster, [64, 64]);
    });
}

#[test]
fn completed_native_result_is_reused_before_any_cache_wrapper_has_published_it() {
    use std::time::{Duration, Instant};
    let (_file, key, _original) = input();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let scheduler = capture_loading::CaptureLoader::new_observed(move |_, _| {
        observed.fetch_add(1, Ordering::Relaxed);
        Ok(())
    });
    let mut first =
        Box::pin(scheduler.load_capture(key.clone(), capture_loading::Priority::Foreground));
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
    let provider: Arc<dyn CaptureProvider> = Arc::new(scheduler);
    let cache = store;
    let lease = futures_lite::future::block_on(load(
        &cache,
        provider.clone(),
        key,
        capture_loading::Priority::Foreground,
    ))
    .unwrap();
    assert!(Arc::ptr_eq(&lease, &produced));
    assert_eq!(
        calls.load(Ordering::Relaxed),
        1,
        "publication handoff must not cause another decode"
    );
    drop((produced, lease));
    assert!(
        weak.upgrade().is_none(),
        "loader discovery must not become optional strong retention"
    );
}

#[test]
fn native_loader_returns_the_requested_decode_and_rejects_a_different_basis() {
    let (_file, key, source) = input();
    let loader = CaptureLoader::new();
    let lease = futures_lite::future::block_on(
        loader.load_capture(key.clone(), capture_loading::Priority::Foreground),
    )
    .unwrap();
    assert!(key.matches(&lease));
    assert_eq!(lease.info(), source.info());
    let mut different = key.info().clone();
    different.transforms.unity.x_axis.x *= 1.01;
    let wrong = CaptureKey::new(key.path(), &different);
    assert!(matches!(
        futures_lite::future::block_on(
            loader.load_capture(wrong, capture_loading::Priority::Foreground)
        ),
        Err(Error::Acquisition(_))
    ));
}
