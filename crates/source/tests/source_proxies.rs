#![cfg(feature = "dng-sdk")]

use antitone_source::{
    DevelopmentRequest, DevelopmentWhiteBalance, FileKey, InspectionRequest, PixelCache, Priority,
    SourceLoader, SourceProxies, source_proxies::disk::DiskCache,
};
use futures_lite::future::block_on;
use std::{path::Path, sync::Arc};

#[test]
fn a_source_only_consumer_can_warm_and_reopen_a_source_proxy() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw/roll-0.dng");
    let directory = tempfile::tempdir().unwrap();
    let disk = || Some(DiskCache::at(directory.path().to_owned()));
    let loader = SourceLoader::new();
    let cache = Arc::new(PixelCache::new(8 << 20));
    let sources = cache.provider(Arc::new(loader.clone()));
    let key = block_on(sources.inspect(InspectionRequest::new(
        path.clone(),
        FileKey::new(&path),
        DevelopmentRequest::new(DevelopmentWhiteBalance::Unity),
    )))
    .unwrap()
    .into_key();
    let proxies = SourceProxies::new(sources, cache.clone(), disk());
    assert!(block_on(proxies.cached(&key)).unwrap().is_none());
    assert!(cache.get(&key).is_none());
    let loaded = block_on(proxies.acquire(key.clone(), Priority::Foreground)).unwrap();
    let native = loaded.developed.unwrap();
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
    let reopened = SourceProxies::new(Arc::new(loader), cold.clone(), disk());
    let hit = block_on(reopened.acquire(key.clone(), Priority::Visible)).unwrap();
    assert!(hit.lookup.disk_hit && hit.developed.is_none());
    assert_eq!(hit.pixels.encoded(), expected);
    drop(hit);
    assert!(cold.get_proxy(&key).is_none());
}
