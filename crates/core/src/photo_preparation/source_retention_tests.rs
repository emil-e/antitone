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

fn prepared_matrix(prepared: &crate::photo_preparation::PreparedSource) -> glam::DMat3 {
    InputSettings::Digital {}
        .positive_matrix(
            prepared.source.camera_to_ap1(),
            prepared.reference.as_ref().map(|reference| reference.ev()),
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
    let scan = Arc::new(
        DevelopedSource::from_raw(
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
    let first_value = matched(1.);
    let second_value = matched(2.);
    let first = crate::photo_preparation::native(
        None,
        &OnceLock::from(first_value.clone()),
        InputSettings::Digital {},
        &original,
    )
    .unwrap();
    let second = crate::photo_preparation::native(
        None,
        &OnceLock::from(second_value.clone()),
        InputSettings::Digital {},
        &original,
    )
    .unwrap();
    let first_proxy = OnceLock::from(first_value);
    let second_proxy = OnceLock::from(second_value);
    assert!(Arc::ptr_eq(&first.source, &second.source));
    assert!(Arc::ptr_eq(&cache.get(&key).unwrap(), &original));
    assert!(Arc::ptr_eq(&cache.get_proxy(&key).unwrap(), &pixels));
    for (prepared, proxy, gain) in [(&first, &first_proxy, 2.), (&second, &second_proxy, 4.)] {
        assert_eq!(prepared_matrix(prepared), scan.camera_to_ap1() * gain);
        crate::photo_preparation::meter_proxy(
            proxy,
            InputSettings::Digital {}.interpretation(),
            &pixels,
            Ok(None),
        );
        assert_eq!(proxy.get().unwrap().ev().exp2(), gain);
        assert!(
            prepared.proxy.is_none(),
            "a recorded value needs no new sampling"
        );
    }
    assert_eq!(
        prepared_matrix(&first),
        scan.camera_to_ap1() * 2.,
        "a later interpretation cannot alter an earlier consumer"
    );
}

#[test]
fn recorded_exposure_outlives_its_cache_without_retaining_optional_pixels() {
    let file = fixture::bayer_dng();
    let scan = Arc::new(
        DevelopedSource::from_raw(
            RawFile::open_uncorrected(file.path()).unwrap(),
            Some([1.; 4]),
        )
        .unwrap(),
    );
    let exposures = crate::exposure_metadata::Store::default();
    let id = crate::project::SourceId(1);
    let reference = exposures.memo(id, file.path());
    assert!(Arc::ptr_eq(&reference, &exposures.memo(id, file.path())));
    reference.set(matched(1.75)).unwrap();
    let owner = Arc::new(SourceCache::new(0));
    let weak = Arc::downgrade(&owner);
    drop(owner);
    assert!(weak.upgrade().is_none());

    let prepared =
        crate::photo_preparation::native(None, &reference, InputSettings::Digital {}, &scan)
            .unwrap();
    assert_eq!(
        prepared_matrix(&prepared),
        scan.camera_to_ap1() * 1.75_f64.exp2()
    );
    assert!(prepared.proxy.is_none());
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
    let loader = SourceLoader::new();
    let provider = loader.provider(Some(Arc::new(SourceCache::new(0))));
    let request = InspectionRequest::new(
        file.path().to_owned(),
        FileKey::new(file.path()),
        DevelopmentRequest::new(DevelopmentWhiteBalance::AsShot),
    );
    let key = block_on(provider.inspect(request)).unwrap().into_key();
    let physical = block_on(provider.load_source(key.clone(), Priority::Foreground)).unwrap();
    let interpreted = crate::photo_preparation::native(
        None,
        &OnceLock::new(),
        InputSettings::Digital {},
        &physical,
    )
    .unwrap();
    drop((physical, provider));

    let next_provider = loader.provider(Some(Arc::new(SourceCache::new(0))));
    let next = block_on(next_provider.load_source(key, Priority::Foreground)).unwrap();
    assert!(
        Arc::ptr_eq(&interpreted.source, &next),
        "live interpreted pixels avoid another decode across scopes"
    );
}
