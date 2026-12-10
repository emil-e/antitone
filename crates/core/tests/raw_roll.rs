#![cfg(all(feature = "raw", target_os = "macos"))]
use antitone::{
    adjustment_layers::{
        AdjustmentLayer, AdjustmentLayerPipeline, AdjustmentLayerSettings, AdjustmentLayerSnapshot,
    },
    color::AP1_TO_XYZ,
    flat_field::FlatField,
    processing::{Calibration, DEFAULT_GAMMA, NegativeInput, Response},
    raw::Rect,
    roll_analysis::{self, FrameSamples, MAX_SAMPLES_PER_FRAME, scalar::samples},
    scan::DevelopedSource,
};
use glam::DVec3;
use std::{fs, path::PathBuf};

#[test]
fn authored_roll_keeps_its_known_baseline_with_isolated_sensor_white_in_film_support() {
    let root =
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("tests/fixtures/raw");
    let paths = [root.join("roll-0.dng"), root.join("roll-1.dng")];
    let originals = paths.each_ref().map(|path| fs::read(path).unwrap());
    let directory = tempfile::tempdir().unwrap();
    let clipped = directory.path().join("roll-0.dng");
    let mut bytes = originals[0].clone();
    // The authored uncompressed strip ends the file. Add a small saturated patch
    // outside the picture: the film-base quantile band should exclude this bright tail.
    let offset = bytes.len() - 512 * 512 * 2;
    for y in 16..24 {
        for x in 16..24 {
            let at = offset + (y * 512 + x) * 2;
            bytes[at..at + 2].copy_from_slice(&4095u16.to_le_bytes());
        }
    }
    fs::write(&clipped, &bytes).unwrap();
    let sources = [clipped, paths[1].clone(), paths[0].clone()];
    let film = Rect {
        x: 8,
        y: 8,
        width: 496,
        height: 496,
    };
    let picture = Rect {
        x: 96,
        y: 96,
        width: 320,
        height: 320,
    };
    let mut owned = Vec::new();
    let mut matrix = None;
    for (index, path) in sources.iter().enumerate() {
        let source = DevelopedSource::open(path, None).unwrap();
        assert_eq!(source.white_balance(), [1.; 4]);
        assert_eq!(source.area(), film);
        if let Some(matrix) = matrix {
            assert_eq!(source.camera_to_ap1(), matrix);
        }
        matrix = Some(source.camera_to_ap1());
        let film_samples = samples(
            &source,
            None,
            film,
            MAX_SAMPLES_PER_FRAME,
            |_| true,
            || false,
        )
        .unwrap()
        .unwrap();
        let picture_samples = samples(
            &source,
            None,
            picture,
            MAX_SAMPLES_PER_FRAME,
            |_| true,
            || false,
        )
        .unwrap()
        .unwrap();
        let saturated = film_samples.pixels.iter().any(|p| p.max_element() >= 1.);
        assert_eq!(saturated, index == 0);
        for (samples, count) in [(&film_samples, 3844), (&picture_samples, 1600)] {
            assert_eq!(samples.attempted, count);
            assert_eq!(samples.pixels.len(), count);
        }
        assert!(
            samples(
                &source,
                None,
                picture,
                MAX_SAMPLES_PER_FRAME,
                |_| true,
                || true
            )
            .unwrap()
            .is_none()
        );
        owned.push((film_samples.pixels, picture_samples.pixels));
    }
    let frames: Vec<_> = owned
        .iter()
        .map(|(film, picture)| FrameSamples {
            film,
            picture,
            camera_to_ap1: matrix.unwrap(),
        })
        .collect();
    let negative = NegativeInput {
        calibration: Calibration {
            dmin: DVec3::splat(0.8),
        },
        response: Response::film(),
        gamma: DEFAULT_GAMMA,
        gamma_balance: Default::default(),
    };
    let contaminated = [frames[0], frames[1]];
    let clean = [frames[2], frames[1]];
    let fit = |frames: &[FrameSamples<'_>]| {
        roll_analysis::estimate(frames, negative, || false)
            .unwrap()
            .unwrap()
    };
    let proposal = fit(&contaminated);
    assert_eq!(proposal, fit(&clean));

    let calibration = proposal.negative.calibration;
    assert!(
        (calibration.dmin - DVec3::splat(3000. / 4031.))
            .abs()
            .max_element()
            <= 2. / 65535.
    );
    let NegativeInput {
        gamma, response, ..
    } = proposal.negative;
    assert_eq!(gamma, DEFAULT_GAMMA);
    assert_eq!(response, Response::film());
    assert_eq!(proposal.photos.len(), 2);
    for statistics in &proposal.frames {
        assert!(statistics.balance_samples >= 256);
        assert!(statistics.exposure_samples >= 512);
    }
    assert_eq!(proposal.photos, vec![AdjustmentLayerSettings::default(); 2]);
    let luminances: Vec<_> = contaminated
        .iter()
        .zip(&proposal.photos)
        .map(|(frame, photo)| {
            let layers =
                AdjustmentLayerSnapshot::new(vec![AdjustmentLayer::global(*photo)]).unwrap();
            let pipeline = AdjustmentLayerPipeline::new(
                proposal.negative,
                proposal.baseline,
                layers,
                matrix.unwrap(),
            )
            .unwrap();
            frame
                .picture
                .iter()
                .map(|&pixel| (AP1_TO_XYZ * pipeline.apply(pixel, [0, 0]).unwrap().rgb).y)
                .sum::<f64>()
                / frame.picture.len() as f64
        })
        .collect();
    // The second frame's authored 3/4 transmission stays brighter after inversion;
    // a shared Roll exposure does not normalize away that density difference.
    assert!(luminances[1] > luminances[0]);
    assert!(
        roll_analysis::estimate(&contaminated, negative, || true)
            .unwrap()
            .is_none()
    );
    for (path, original) in paths.iter().zip(originals) {
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn scalar_sampling_applies_the_captured_gain_at_the_original_pixel_centre() {
    let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/roll-0.dng");
    let source = DevelopedSource::open(&path, None).unwrap();
    let area = source.area();
    let patch = Rect {
        x: area.x + 16,
        y: area.y + 16,
        width: 8,
        height: 8,
    };
    let left = DVec3::new(0.8, 1.1, 1.);
    let right = DVec3::new(1.4, 0.9, 1.3);
    let map = FlatField::from_nodes(
        [patch.x, patch.y, patch.width, patch.height],
        [2, 2],
        vec![left, right, left, right],
    )
    .unwrap();
    let camera = source
        .camera_image()
        .unwrap()
        .pixel(patch.x + 4, patch.y + 4)
        .unwrap();
    assert!(camera.min_element() > 0.);

    let uncorrected = samples(&source, None, patch, 1, |r| r == patch, || false)
        .unwrap()
        .unwrap();
    let corrected = samples(&source, Some(&map), patch, 1, |r| r == patch, || false)
        .unwrap()
        .unwrap();
    assert_eq!(uncorrected.pixels, [camera]);
    assert_eq!(corrected.attempted, 1);
    assert_eq!(corrected.pixels.len(), 1);
    let expected = camera * left.lerp(right, 4.5 / 8.);
    assert!((corrected.pixels[0] - expected).abs().max_element() < 1e-12);
}

#[test]
fn spatial_support_selects_original_samples_without_rephasing_the_grid() {
    let fixture = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let original_bytes = fs::read(&fixture).unwrap();
    let mut bytes = original_bytes.clone();
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let entries = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
    let strip = (0..entries)
        .map(|i| ifd + 2 + i * 12)
        .find(|i| u16::from_le_bytes(bytes[*i..*i + 2].try_into().unwrap()) == 273)
        .unwrap();
    let offset = u32::from_le_bytes(bytes[strip + 8..strip + 12].try_into().unwrap()) as usize;
    for (top, code) in [(16, 4095u16), (80, 64u16)] {
        for y in top..top + 32 {
            for x in 16..48 {
                let at = offset + (y * 256 + x) * 2;
                bytes[at..at + 2].copy_from_slice(&code.to_le_bytes());
            }
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("clipped.dng");
    fs::write(&path, &bytes).unwrap();
    let source = DevelopedSource::open(&path, None).unwrap();
    let area = source.area();
    let original = samples(
        &source,
        None,
        area,
        MAX_SAMPLES_PER_FRAME,
        |_| true,
        || false,
    )
    .unwrap()
    .unwrap();
    let mut footprints = vec![];
    let unrestricted = samples(
        &source,
        None,
        area,
        MAX_SAMPLES_PER_FRAME,
        |r| {
            footprints.push(r);
            true
        },
        || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(unrestricted.pixels, original.pixels);
    assert_eq!(unrestricted.attempted, original.attempted);
    assert_eq!(original.attempted, original.pixels.len());
    assert!(original.pixels.contains(&DVec3::ZERO));
    assert!(original.pixels.iter().any(|p| p.max_element() >= 1.));
    let mut seen = vec![];
    let excluded = samples(
        &source,
        None,
        area,
        MAX_SAMPLES_PER_FRAME,
        |r| {
            seen.push(r);
            false
        },
        || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(seen, footprints);
    assert_eq!(excluded.attempted, 0);
    assert!(excluded.pixels.is_empty());
    let mut subset = vec![];
    let half = samples(
        &source,
        None,
        area,
        MAX_SAMPLES_PER_FRAME,
        |r| {
            subset.push(r);
            r.x + r.width <= area.x + area.width / 2
        },
        || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(subset, footprints);
    assert_eq!(
        half.attempted,
        footprints
            .iter()
            .filter(|r| r.x + r.width <= area.x + area.width / 2)
            .count()
    );
    assert_eq!(half.attempted, half.pixels.len());
    assert!(half.pixels.contains(&DVec3::ZERO));
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert_eq!(fs::read(fixture).unwrap(), original_bytes);
}
