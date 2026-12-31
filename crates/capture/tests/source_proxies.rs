#![cfg(feature = "dng-sdk")]

use antitone_capture::{
    CaptureLoader, CaptureProxies, CaptureProxy, FileKey, InspectionRequest, PixelCache, Priority,
    capture_proxies::disk::DiskCache,
};
use futures_lite::future::block_on;
use std::{path::Path, sync::Arc};

#[test]
fn a_source_only_consumer_can_warm_and_reopen_a_source_proxy() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw/roll-0.dng");
    let directory = tempfile::tempdir().unwrap();
    let disk = || Some(DiskCache::at(directory.path().to_owned()));
    let loader = CaptureLoader::new();
    let cache = Arc::new(PixelCache::new(8 << 20));
    let sources = cache.provider(Arc::new(loader.clone()));
    let key = block_on(sources.inspect(InspectionRequest::new(path.clone(), FileKey::new(&path))))
        .unwrap()
        .into_key();
    let proxies = CaptureProxies::new(sources, cache.clone(), disk());
    assert!(block_on(proxies.cached(&key)).unwrap().is_none());
    assert!(cache.get(&key).is_none());
    let loaded = block_on(
        proxies.acquire(key.clone(), Priority::Foreground, |source, stopped| {
            assert!(!stopped());
            let size = CaptureProxy::dimensions_for(source.area())?;
            let samples = vec![[-0.25, 1., 1.5, 0.]; (size[0] * size[1]) as usize];
            CaptureProxy::from_samples(&source, samples)
        }),
    )
    .unwrap();
    let native = loaded.capture.unwrap();
    assert!(Arc::ptr_eq(&cache.get(&key).unwrap(), &native));
    assert!(Arc::ptr_eq(
        &block_on(proxies.cached(&key)).unwrap().unwrap(),
        &loaded.pixels,
    ));
    let expected = loaded.pixels.encoded().to_vec();
    drop((native, loaded.pixels, proxies, cache));
    loader.close();

    // No original can be acquired through the closed loader or the empty memory cache.
    let cold = Arc::new(PixelCache::new(0));
    let reopened = CaptureProxies::new(Arc::new(loader), cold.clone(), disk());
    let hit = block_on(reopened.acquire(key.clone(), Priority::Visible, |_, _| {
        panic!("a hit does not sample the RAW")
    }))
    .unwrap();
    assert!(hit.lookup.disk_hit && hit.capture.is_none());
    assert_eq!(hit.pixels.encoded(), expected);
    drop(hit);
    assert!(cold.get_proxy(&key).is_none());
}
