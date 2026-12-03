use super::*;

#[test]
fn a_camera_patch_mean_includes_every_developed_pixel() {
    let file = fixture::bayer_dng_with_as_shot_samples([1; 3], |x, y| {
        let ramp = (64 * x + 256 * y) as u16;
        [4000 + ramp, 8000 + ramp, 12000 + ramp]
    });
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    let image = raw.develop_camera([1.; 4]).unwrap();
    let area = Rect::from([31, 31, 2, 2]);
    let samples = [[31, 31], [32, 31], [31, 32], [32, 32]].map(|[x, y]| image.pixel(x, y).unwrap());
    assert!(samples.windows(2).all(|pair| pair[0] != pair[1]));
    let expected = samples.into_iter().sum::<DVec3>() / 4.;
    assert!(
        (image.sample_mean(area, DMat3::IDENTITY).unwrap() - expected)
            .abs()
            .max_element()
            < 1e-12
    );
    assert!(
        image
            .sample_mean(Rect { width: 0, ..area }, DMat3::IDENTITY)
            .is_err()
    );
}

#[test]
fn recorded_orientations_seed_every_tiff_case_as_turns_and_flips() {
    use crate::geometry::{Flips, PhotoOrientation, QuarterTurns};
    const MIRROR: Flips = Flips {
        horizontal: true,
        vertical: false,
    };
    let identity = PhotoOrientation {
        turns: QuarterTurns::Zero,
        flips: Flips::default(),
    };
    let turned = |turns| PhotoOrientation {
        turns,
        flips: Flips::default(),
    };
    let mirrored = |turns| PhotoOrientation {
        turns,
        flips: MIRROR,
    };
    for (tiff, flip, expected) in [
        (1u32, 0i32, identity),
        (2, 1, mirrored(QuarterTurns::Zero)),
        (3, 3, turned(QuarterTurns::Two)),
        (
            4,
            2,
            PhotoOrientation {
                turns: QuarterTurns::Zero,
                flips: Flips {
                    horizontal: false,
                    vertical: true,
                },
            },
        ),
        (5, 4, mirrored(QuarterTurns::One)),
        (6, 6, turned(QuarterTurns::One)),
        (7, 7, mirrored(QuarterTurns::Three)),
        (8, 5, turned(QuarterTurns::Three)),
    ] {
        assert_eq!(
            photo_orientation_from_libraw_flip(flip).unwrap(),
            expected,
            "TIFF {tiff}, LibRaw flip {flip}"
        );
    }
    assert!(photo_orientation_from_libraw_flip(-1).is_err());
    assert!(photo_orientation_from_libraw_flip(8).is_err());
}

/// Seeded orientation must display exactly what LibRaw's own writer emits with
/// `user_flip` honoured (`LibRaw::flip_index` in file_write.cpp): the oriented
/// pixel (x, y) reads the native sensor pixel flip_index returns for (row=y, col=x).
#[test]
fn seeded_orientation_displays_libraw_flip_index_pixels() {
    use crate::geometry::{Orientation, OrientedPoint, RollOrientation, SourceRegion};
    let area = SourceRegion::from([3, 5, 52, 34]);
    for flip in 0..=7 {
        let seed = photo_orientation_from_libraw_flip(flip).unwrap();
        let orientation = Orientation::new(area, RollOrientation::default(), seed).unwrap();
        let [width, height] = [area.width, area.height];
        let [displayed_width, displayed_height] = orientation.size();
        for (col, row) in [
            (0, 0),
            (0, 3),
            (17, 0),
            (displayed_width - 1, displayed_height - 1),
            (displayed_width / 2, displayed_height / 2),
        ] {
            let mut source_row = row;
            let mut source_col = col;
            if flip & 4 != 0 {
                std::mem::swap(&mut source_row, &mut source_col);
            }
            if flip & 2 != 0 {
                source_row = height - 1 - source_row;
            }
            if flip & 1 != 0 {
                source_col = width - 1 - source_col;
            }
            let expected = source_row * width + source_col;
            // Oriented size swaps axes exactly when the seed turns a quarter.
            let oriented = orientation
                .oriented_to_source(OrientedPoint([f64::from(col) + 0.5, f64::from(row) + 0.5]));
            let local_x = oriented.0[0] - f64::from(area.x);
            let local_y = oriented.0[1] - f64::from(area.y);
            assert_eq!(
                (local_y.floor() * f64::from(width) + local_x.floor()) as i64,
                i64::from(expected),
                "flip {flip} at ({col}, {row})"
            );
        }
    }
}

#[cfg(feature = "project")]
#[test]
fn capture_time_comes_from_valid_exif_original_not_digitization() {
    let original = fixture::bayer_dng_with_exif_date(0x9003, b"2024:02:29 15:07:18\0");
    let digitized = fixture::bayer_dng_with_exif_date(0x9004, b"2024:02:29 15:07:18\0");
    let invalid = fixture::bayer_dng_with_exif_date(0x9003, b"2023:02:29 15:07:18\0");
    let time = |file: &fixture::FixturePath| {
        RawFile::open(file.path())
            .unwrap()
            .metadata()
            .capture_time()
            .map(u64::from)
    };
    assert_eq!(time(&original), Some(20240229150718));
    assert_eq!(time(&digitized), None);
    assert_eq!(time(&invalid), None);
}

#[test]
fn d65_to_d60_preserves_neutral_and_rejects_missing_camera_matrix() {
    let neutral = camera_to_ap1(CameraBasis::LinearSrgb(DMat3::IDENTITY)).unwrap() * DVec3::ONE;
    assert!((neutral - DVec3::ONE).abs().max_element() < 2e-7);
    assert!(camera_to_ap1(CameraBasis::LinearSrgb(DMat3::ZERO)).is_err());
}

#[test]
#[ignore = "read-only local portrait Canon RAW sample; composition-seed invariant"]
fn portrait_sources_seed_the_composition_orientation_setting() {
    let path = Path::new("samples/raw-downloads/negative-scans/negadoctor-challenge-canondslr.CR2");
    let mut raw = RawFile::open(path).unwrap();
    assert_eq!(raw.metadata().flip, 6);
    assert_eq!(
        raw.metadata().photo_orientation().unwrap(),
        crate::geometry::PhotoOrientation {
            turns: crate::geometry::QuarterTurns::One,
            flips: crate::geometry::Flips::default(),
        }
    );
    // The developed raster keeps native sensor orientation; only the setting rotates.
    let image = raw.develop_camera(raw.metadata().as_shot_wb()).unwrap();
    assert!(image.width > image.height);
    assert_eq!(
        [image.width, image.height],
        raw.metadata().source_dimensions().unwrap()
    );
}
