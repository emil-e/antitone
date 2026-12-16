#![cfg(feature = "native")]

use antitone_raw::{CameraBasis, DemosaicBackend, RawFile, Rect};

#[cfg(feature = "dng-sdk")]
#[allow(dead_code)]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[path = "../../../tests/support/raw_fixture.rs"]
mod raw_fixture;

#[test]
fn libraw_bayer_freezes_integer_camera_samples_and_preserves_the_native_basis() {
    let file = raw_fixture::bayer_dng();
    // Select LibRaw even when the SDK route is enabled for ordinary DNG opens.
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    assert!(
        matches!(raw.metadata().camera_basis(), CameraBasis::LinearSrgb(matrix) if matrix.is_finite() && matrix.determinant().abs() > 0.1)
    );
    assert!(raw.camera_image().is_err());
    raw.develop_camera([1.; 4]).unwrap();
    let source = raw.freeze().unwrap();
    assert_eq!(source.demosaic_backend(), DemosaicBackend::LibRaw);
    let image = source.camera_image().unwrap();
    assert_eq!([image.width, image.height], [raw_fixture::SIDE; 2]);
    assert!(!image.is_continuous());
    let codes = image.read_codes(Rect::from([30, 30, 4, 3])).unwrap();
    for code in codes {
        for (actual, expected) in code[..3].iter().zip([8000, 16000, 24000]) {
            assert!(actual.abs_diff(expected) <= 1, "{code:?}");
        }
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn sdk_identifies_camera_dng_even_when_libraw_skips_the_entire_directory() {
    // Pinned LibRaw stops before visiting DNGVersion when an IFD exceeds 512 entries.
    let file = dng_fixture::Fixture {
        extra: (56_000..56_512).map(|id| (id, 1, vec![0])).collect(),
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    }
    .write();
    let path = file.path().with_file_name("camera.raw");
    std::fs::rename(file.path(), &path).unwrap();
    assert!(RawFile::open_uncorrected(&path).is_err());

    let mut raw = RawFile::open(&path).unwrap();
    let metadata = raw.metadata();
    assert_eq!(metadata.camera_model(), "Antitone SDK adapter fixture");
    assert_eq!(metadata.as_shot_wb(), [2., 1., 1.5, 1.]);
    assert_ne!(metadata.filters, 0);
    let image = raw.develop_camera(metadata.as_shot_wb()).unwrap();
    assert_eq!(image.pixel(20, 20).unwrap().to_array(), [0.5, 0.375, 0.75]);
    assert_eq!(raw.demosaic_backend(), Some(DemosaicBackend::DngSdk));
}

#[cfg(feature = "dng-sdk")]
#[test]
fn date_only_and_development_use_the_same_unmodified_original_field() {
    let date = *b"2020:03:04 15:06:07\0";
    for (other, expected) in [
        (None, date),
        (Some(date), date),
        (Some(*b"2022:03:04 15:06:07\0"), [0; 20]),
    ] {
        let file = dng_fixture::Fixture {
            extra: vec![(36867, 2, date.to_vec())],
            date_time_original: other,
            ..Default::default()
        }
        .write();
        let raw = RawFile::open(file.path()).unwrap();
        assert_eq!(raw.metadata().capture_time_bytes(), &expected[..19]);
        assert_eq!(
            antitone_raw::read_capture_time(file.path()).unwrap(),
            expected[..19]
        );
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn linear_raw_freezes_lossless_camera_values_without_bayer_development() {
    let mut authored = dng_fixture::Fixture::lossless_linear_rgb();
    authored.marker = Some((26, 24, 128));
    let file = authored.write();
    let wb = [2., 1., 1.5, 1.];
    let mut raw = RawFile::open_with_wb(file.path(), Some(wb)).unwrap();
    let area = raw.metadata().image_area().unwrap();
    assert_eq!(area, Rect::from([3, 5, 48, 46]));
    let CameraBasis::XyzD50 { camera: before, .. } = raw.metadata().camera_basis() else {
        panic!("the SDK header must supply the developed basis");
    };
    assert!(before.is_finite() && before.determinant() != 0.);
    raw.develop_camera(wb).unwrap();
    let source = raw.freeze().unwrap();
    assert_eq!(source.demosaic_backend(), DemosaicBackend::DngSdk);
    assert_eq!(source.metadata().image_area().unwrap(), area);
    let CameraBasis::XyzD50 { camera, .. } = source.metadata().camera_basis() else {
        panic!("development lost the SDK basis");
    };
    assert_eq!(camera, before);
    let image = source.camera_image().unwrap();
    assert!(image.is_continuous());
    // Linearization is code²/64; the table's black entry is 64 and white is 4160.
    // The marker is relative to the 6,4 active origin, not to the default crop.
    let codes = |v: [f32; 3]| v.map(|value| value / 4096. * 65535.);
    assert_eq!(
        &image.pixel_samples(20, 20).unwrap()[..3],
        &codes([384., 192., 288.])
    );
    assert_eq!(
        &image.pixel_samples(21, 20).unwrap()[..3],
        &codes([1920., 2240., 6048.])
    );
    assert!(image.read_codes(Rect::from([20, 20, 1, 1])).is_err());
}
