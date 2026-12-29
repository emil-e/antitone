use super::*;

use std::path::Path;

#[cfg(feature = "gpu")]
#[test]
fn a_camera_patch_mean_includes_every_developed_pixel() {
    let file = fixture::bayer_dng_with_as_shot_samples([1; 3], |x, y| {
        let ramp = (64 * x + 256 * y) as u16;
        [4000 + ramp, 8000 + ramp, 12000 + ramp]
    });
    use crate::photographic::camera;
    let (device, queue) = crate::gpu::test_device();
    let context = crate::evaluation::Context::new(&device, Default::default());
    let source = crate::scan::CapturedSource::open(file.path()).unwrap();
    let area = Rect::from([31, 31, 2, 2]);
    let read = |area, size| {
        camera::read(
            &context,
            &queue,
            camera::camera_source(&source).unwrap(),
            area,
            size,
            || false,
        )
    };
    let samples = read(area, [2, 2]).unwrap();
    assert!(samples.windows(2).all(|pair| pair[0] != pair[1]));
    let mean = read(area, [1, 1]).unwrap()[0];
    for c in 0..3 {
        let expected = samples.iter().map(|p| p[c]).sum::<f32>() / 4.;
        assert!((mean[c] - expected).abs() < 1e-7);
    }
    assert!(read(Rect { width: 0, ..area }, [1, 1]).is_err());
}

#[test]
fn recorded_orientations_seed_every_tiff_case_as_turns_and_flips() {
    use crate::geometry::{Orientation, QuarterTurns};
    let identity = Orientation::default();
    let turned = |turns| Orientation { turns, ..identity };
    let mirrored = |turns| Orientation {
        turns,
        flip_horizontal: true,
        ..identity
    };
    for (tiff, flip, expected) in [
        (1u32, 0i32, identity),
        (2, 1, mirrored(QuarterTurns::Zero)),
        (3, 3, turned(QuarterTurns::Two)),
        (
            4,
            2,
            Orientation {
                flip_vertical: true,
                ..identity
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
    use crate::geometry::{Orientation, OrientedPoint, SourceOrientation, SourceRegion};
    let area = SourceRegion::from([3, 5, 52, 34]);
    for flip in 0..=7 {
        let seed = photo_orientation_from_libraw_flip(flip).unwrap();
        let orientation = SourceOrientation::new(area, Orientation::default(), seed).unwrap();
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

#[test]
#[ignore = "read-only local portrait Canon RAW sample; composition-seed invariant"]
fn portrait_sources_seed_the_composition_orientation_setting() {
    let path = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../samples/raw-downloads/negative-scans/negadoctor-challenge-canondslr.CR2"
    ));
    let raw = crate::scan::CapturedSource::open(path).unwrap();
    assert_eq!(raw.capture_flip().unwrap(), 6);
    assert_eq!(
        photo_orientation_from_libraw_flip(raw.capture_flip().unwrap()).unwrap(),
        crate::geometry::Orientation {
            turns: crate::geometry::QuarterTurns::One,
            ..Default::default()
        }
    );
    // The developed raster keeps native sensor orientation; only the setting rotates.
    let image = raw.area();
    assert!(image.width > image.height);
    assert_eq!(image, raw.capture().header().developed_area());
}
