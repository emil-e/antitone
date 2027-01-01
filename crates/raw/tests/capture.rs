#![cfg(feature = "native")]

use antitone_raw::capture::{self, Colour, Samples};

#[cfg(feature = "dng-sdk")]
#[allow(dead_code)]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[path = "../../../tests/support/raw_fixture.rs"]
mod raw_fixture;

#[test]
fn standard_bayer_preserves_integer_sites_and_the_native_colour_basis() {
    let file = raw_fixture::bayer_dng();
    let raw = capture::decode(file.path()).unwrap();
    let header = raw.header();
    assert_eq!(header.geometry.raster, [raw_fixture::SIDE; 2]);
    assert_eq!(header.acquisition, Default::default());
    let matrix = match &header.colour {
        Colour::Matrix { to_linear_srgb, .. } => to_linear_srgb,
        #[cfg(feature = "dng-sdk")]
        Colour::Profile(profile) => &profile.unity_to_xyz_d50,
    };
    assert!(matrix.is_finite() && matrix.determinant().abs() > 0.1);
    let Samples::Mosaic { sites, pattern } = raw.samples() else {
        panic!("expected unscaled mosaic");
    };
    assert_eq!(pattern.period(), 2);
    assert_eq!(sites.len(), raw_fixture::SIDE.pow(2) as usize);
    for y in 0..raw_fixture::SIDE {
        for x in 0..raw_fixture::SIDE {
            let code = [8000, 16000, 24000][pattern.at(x, y).channel()];
            assert_eq!(sites[(y * raw_fixture::SIDE + x) as usize], code);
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
    let request = capture::Decode::new(&path).unwrap();
    assert!(request.uses_sdk());
    let raw = request.run(1).unwrap();
    let header = raw.header();
    assert_eq!(header.make, "Antitone");
    assert_eq!(header.model, "SDK adapter fixture");
    assert_eq!(header.colour.capture_balance(), Some([2., 1., 1.5]));
    assert!(matches!(header.colour, Colour::Profile(_)));
    let Samples::Mosaic { sites, pattern } = raw.samples() else {
        panic!("expected SDK mosaic");
    };
    for (x, y) in [(20, 20), (21, 20), (21, 21)] {
        let signal = [1024, 1536, 2048][pattern.at(x, y).channel()];
        assert_eq!(sites[(y * 64 + x) as usize], 64 + signal);
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn date_only_and_capture_use_the_same_unmodified_original_field() {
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
        let header = capture::inspect(file.path()).unwrap();
        let raw = capture::decode(file.path()).unwrap();
        assert_eq!(header.date_time_original, expected[..19]);
        assert_eq!(raw.header().date_time_original, header.date_time_original);
        assert_eq!(
            antitone_raw::read_capture_time(file.path()).unwrap(),
            header.date_time_original
        );
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn linear_raw_keeps_lossless_codes_in_the_stored_frame_and_preserves_the_profile() {
    let mut authored = dng_fixture::Fixture::lossless_linear_rgb();
    authored.marker = Some((26, 24, 128));
    let file = authored.write();
    let header = capture::inspect(file.path()).unwrap();
    let raw = capture::decode(file.path()).unwrap();
    assert_eq!(header.geometry, raw.header().geometry);
    assert_eq!(header.geometry.crop, [3, 5, 48, 46].into());
    let basis = |header: &capture::Header| {
        let Colour::Profile(profile) = &header.colour else {
            panic!("expected SDK colour profile");
        };
        profile.unity_to_xyz_d50
    };
    let matrix = basis(&header);
    assert!(matrix.is_finite() && matrix.determinant() != 0.);
    assert_eq!(basis(raw.header()), matrix);
    let Samples::CameraRgb(rgb) = raw.samples() else {
        panic!("expected LinearRaw codes");
    };
    assert_eq!(rgb[24 * 64 + 26], [128; 3]);
    assert_eq!(rgb[24 * 64 + 27], [256, 384, 512]);
    let levels = raw.calibration();
    assert_eq!(levels.linearization[128], 256);
    assert_eq!(levels.linearization[512], 4096);
    assert!(
        levels
            .levels
            .iter()
            .all(|site| site.black == 64. && site.white == 4160.)
    );
}
