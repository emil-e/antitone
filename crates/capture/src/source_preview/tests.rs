use super::*;
use crate::{CaptureInfo, LoadedCapture};
use glam::DVec3;

#[test]
fn viewing_white_operates_in_camera_channels_not_working_rgb() {
    let basis = DMat3::from_cols(
        DVec3::new(0.8, 0.1, -0.05),
        DVec3::new(0.2, 0.85, 0.1),
        DVec3::new(-0.1, 0.05, 0.95),
    );
    let mut info = CaptureInfo::synthetic([0, 0, 1, 1], basis.to_cols_array_2d());
    info.transforms.as_shot = Some(basis * DMat3::from_diagonal(DVec3::new(2., 1., 4.)));
    let sensor = DVec3::new(0.25, 0.5, 0.125);
    let view = info
        .transforms
        .viewing()
        .transform(SourceWhiteBalance::AsShot);
    let expected = basis * DVec3::splat(0.5);
    assert!((view * (basis * sensor) - expected).abs().max_element() < 1e-12);
}

#[test]
fn authored_as_shot_white_reports_a_neutral_without_mutating_the_sensor() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 32000], [4, 2, 1]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let camera = DVec3::new(0.125, 0.25, 0.5);
    let preview = scan.info().transforms.viewing();
    let unbalanced = scan.info().transforms.unity * camera;
    let viewed = preview.transform(SourceWhiteBalance::AsShot) * unbalanced;
    assert!((viewed.x / viewed.y - 1.).abs() < 0.001, "{viewed}");
    assert!((viewed.z / viewed.y - 1.).abs() < 0.001, "{viewed}");
    assert!((viewed - unbalanced).abs().max_element() > 0.05);
    let antitone_raw::capture::Samples::Mosaic { sites, .. } = scan.raw().samples() else {
        panic!("expected mosaic");
    };
    assert_eq!([sites[0], sites[1], sites[65]], [8000, 16000, 32000]);
}

#[cfg(feature = "dng-sdk")]
#[test]
fn sdk_viewing_adjustment_uses_the_profile_without_repeating_capture_gains() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 32000], [2, 1, 2]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let sensor = DVec3::new(0.125, 0.25, 0.5);
    let transforms = scan.info().transforms;
    let preview = scan.info().transforms.viewing();
    let unity = transforms.unity * sensor;
    let shot = preview.transform(SourceWhiteBalance::AsShot) * unity;
    let daylight = preview.transform(SourceWhiteBalance::Daylight) * unity;
    assert!(
        (shot - transforms.as_shot.unwrap() * sensor)
            .abs()
            .max_element()
            < 1e-12
    );
    assert!(
        (daylight - transforms.daylight.unwrap() * sensor)
            .abs()
            .max_element()
            < 1e-12
    );
    assert!((daylight - shot).abs().max_element() > 0.01);
}

#[test]
fn missing_or_unusable_viewing_metadata_falls_back_without_mutating_it() {
    let mut info = CaptureInfo::synthetic([0, 0, 1, 1], DMat3::IDENTITY.to_cols_array_2d());
    let daylight = DMat3::from_diagonal(DVec3::new(2., 1., 1.5));
    info.transforms.daylight = Some(daylight);
    info.transforms.as_shot = None;
    assert_eq!(
        info.transforms
            .viewing()
            .transform(SourceWhiteBalance::AsShot),
        daylight
    );
    for gain in [0., f64::NAN, -1., 1e300, 65537., 1. / 65537.] {
        info.transforms.as_shot = Some(DMat3::from_diagonal(DVec3::new(gain, 1., 1.)));
        assert_eq!(
            info.transforms
                .viewing()
                .transform(SourceWhiteBalance::AsShot),
            daylight
        );
    }
    for gain in [65536., 1. / 65536.] {
        let basis = DMat3::from_diagonal(DVec3::new(gain, 1., 1.));
        info.transforms.as_shot = Some(basis);
        assert_eq!(
            info.transforms
                .viewing()
                .transform(SourceWhiteBalance::AsShot),
            basis
        );
    }
    info.transforms.unity = DMat3::ZERO;
    assert_eq!(
        info.transforms
            .viewing()
            .transform(SourceWhiteBalance::AsShot),
        DMat3::IDENTITY
    );
}
