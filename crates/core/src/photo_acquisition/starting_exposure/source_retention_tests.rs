use super::meter;
use crate::{
    exposure_reference::{ReferenceExposure, StartingExposure},
    processing::InputSettings,
    raw::{RawFile, fixture},
    scan::DevelopedSource,
    source::Development,
};
use crate::{
    scan::CameraPixels,
    source::{SourceCache, SourceKey},
};
use std::sync::Arc;
use std::sync::OnceLock;

fn matrix(source: &DevelopedSource, reference: &ReferenceExposure) -> glam::DMat3 {
    InputSettings::Digital {}
        .positive_matrix(source.camera_to_ap1(), Some(reference.ev()))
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
    let scan = Arc::new(
        DevelopedSource::from_fixture(
            RawFile::open_uncorrected(file.path()).unwrap(),
            Some([1.; 4]),
        )
        .unwrap(),
    );
    let original = scan.clone();
    let pixels = Arc::new(CameraPixels::from_source(&scan).unwrap());
    let development =
        Development::from_developed(&original, crate::source::DevelopmentWhiteBalance::AsShot)
            .unwrap();
    let key = SourceKey::capture(file.path(), &development).unwrap();
    let cache = Arc::new(SourceCache::new(64 << 20));
    cache.publish_source(key.clone(), original.clone()).unwrap();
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
        });
        assert_eq!(matrix(&photo, &exposure), scan.camera_to_ap1() * gain);
    }
    assert_eq!(
        matrix(&scan, first.get().unwrap()),
        scan.camera_to_ap1() * 2.,
        "a later interpretation cannot alter an earlier consumer"
    );
}

#[test]
fn recorded_exposure_outlives_its_cache_without_retaining_optional_pixels() {
    let file = fixture::bayer_dng();
    let scan = Arc::new(
        DevelopedSource::from_fixture(
            RawFile::open_uncorrected(file.path()).unwrap(),
            Some([1.; 4]),
        )
        .unwrap(),
    );
    let reference = OnceLock::new();
    reference.set(matched(1.75)).unwrap();
    let owner = Arc::new(SourceCache::new(0));
    let weak = Arc::downgrade(&owner);
    drop(owner);
    assert!(weak.upgrade().is_none());

    let exposure = meter(&reference, Ok(None), |_| panic!("no samples needed"));
    assert_eq!(
        matrix(&scan, &exposure),
        scan.camera_to_ap1() * 1.75_f64.exp2()
    );
}

#[cfg(feature = "gpu")]
#[test]
fn an_interpreted_pixel_lease_remains_discoverable_across_cache_scopes() {
    use crate::source::{
        DevelopmentRequest, DevelopmentWhiteBalance, FileKey, InspectionRequest, Priority,
        SourceLoader,
    };
    use futures_lite::future::block_on;

    let file = fixture::bayer_dng();
    let loader = SourceLoader::for_tests();
    let provider = loader.provider(Some(Arc::new(SourceCache::new(0))));
    let request = InspectionRequest::new(
        file.path().to_owned(),
        FileKey::new(file.path()),
        DevelopmentRequest::new(DevelopmentWhiteBalance::AsShot),
    );
    let key = block_on(provider.inspect(request)).unwrap().into_key();
    let facts = Arc::new(crate::photo_acquisition::PhotoFacts::new(
        key.file().clone(),
        None,
    ));
    let (photo, _) = block_on(
        crate::photo_acquisition::Photos { sources: provider }.acquire(
            file.path().into(),
            facts,
            &InputSettings::Digital {},
            None,
        ),
    )
    .unwrap();
    assert!(photo.reference.is_some());

    let next_provider = loader.provider(Some(Arc::new(SourceCache::new(0))));
    let next = block_on(next_provider.load_source(key, Priority::Foreground)).unwrap();
    assert!(
        Arc::ptr_eq(&photo.developed, &next),
        "live interpreted pixels avoid another decode across scopes"
    );
}
