use super::meter;
use crate::capture::{CaptureKey, PixelCache};
use crate::{
    exposure_reference::{ReferenceExposure, StartingExposure},
    processing::InputSettings,
    raw::fixture,
    scan::LoadedCapture,
};
use std::sync::Arc;
use std::sync::OnceLock;

fn matrix(source: &LoadedCapture, reference: &ReferenceExposure) -> glam::DMat3 {
    InputSettings::Digital {}
        .positive_matrix(
            source.info().transforms.as_shot.unwrap(),
            Some(reference.ev()),
        )
        .unwrap()
}

fn matched(ev: f64) -> ReferenceExposure {
    ReferenceExposure::Matched(StartingExposure {
        ev,
        samples: 1024,
        spread: 0.01,
    })
}

#[test]
fn independent_exposure_values_share_the_same_cached_native_and_proxy_pixels() {
    let file = fixture::bayer_dng();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let original = scan.clone();
    let (device, queue) = crate::gpu::test_device();
    let context = crate::evaluation::Context::new(&device, Default::default());
    let pixels = Arc::new(crate::photographic::camera::proxy(&context, &queue, &scan).unwrap());
    let key = CaptureKey::new(file.path(), original.info());
    let cache = Arc::new(PixelCache::new(64 << 20));
    cache
        .publish_capture(key.clone(), original.clone())
        .unwrap();
    cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
    let first = OnceLock::from(matched(1.));
    let second = OnceLock::from(matched(2.));
    for (reference, gain) in [(&first, 2.), (&second, 4.)] {
        let photo = cache.get(&key).unwrap();
        let proxy = cache.get_proxy(&key).unwrap();
        assert!(Arc::ptr_eq(&photo, &original));
        assert!(Arc::ptr_eq(&proxy, &pixels));
        let exposure = meter(reference, Ok(None), |_| {
            panic!("recorded exposure needs no sampling")
        })
        .unwrap();
        assert_eq!(
            matrix(&photo, &exposure),
            scan.info().transforms.as_shot.unwrap() * gain
        );
    }
    assert_eq!(
        matrix(&scan, first.get().unwrap()),
        scan.info().transforms.as_shot.unwrap() * 2.,
        "a later interpretation cannot alter an earlier consumer"
    );
}

#[test]
fn recorded_exposure_outlives_its_cache_without_retaining_optional_pixels() {
    let file = fixture::bayer_dng();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let reference = OnceLock::new();
    reference.set(matched(1.75)).unwrap();
    let owner = Arc::new(PixelCache::new(0));
    let weak = Arc::downgrade(&owner);
    drop(owner);
    assert!(weak.upgrade().is_none());

    let exposure = meter(&reference, Ok(None), |_| panic!("no samples needed")).unwrap();
    assert_eq!(
        matrix(&scan, &exposure),
        scan.info().transforms.as_shot.unwrap() * 1.75_f64.exp2()
    );
}

#[cfg(feature = "gpu")]
#[test]
fn an_interpreted_pixel_lease_remains_discoverable_across_cache_scopes() {
    use crate::capture::{CaptureLoader, FileKey, InspectionRequest, Priority};
    use futures_lite::future::block_on;

    let file = fixture::bayer_dng();
    let loader = CaptureLoader::new();
    let provider = loader.provider(Some(Arc::new(PixelCache::new(0))));
    let request = InspectionRequest::new(file.path().to_owned(), FileKey::new(file.path()));
    let key = block_on(provider.inspect(request)).unwrap().into_key();
    let facts = Arc::new(crate::photo_acquisition::PhotoFacts::new(
        key.file().clone(),
        None,
    ));
    let (device, queue) = crate::gpu::test_device();
    let context = crate::evaluation::Context::new(&device, Default::default());
    let photo = block_on(
        crate::photo_acquisition::Photos { captures: provider }.acquire(
            file.path().into(),
            facts.clone(),
            &InputSettings::Digital {},
            None,
            &context,
            &queue,
        ),
    )
    .unwrap();
    assert!(facts.reference.get().is_some());

    let next_provider = loader.provider(Some(Arc::new(PixelCache::new(0))));
    let next = block_on(next_provider.load_capture(key, Priority::Foreground)).unwrap();
    assert!(
        Arc::ptr_eq(photo.inputs().first(), &next),
        "live interpreted pixels avoid another decode across scopes"
    );
}
