use super::*;
use antitone_dinov2::PHOTO_SIDE;
use burn::tensor::Device;
use std::sync::LazyLock;

static DEVICE: LazyLock<Device> = LazyLock::new(Device::flex);
static ENCODER: Encoder = Encoder::new(&DEVICE);
static PREDICTOR: Predictor = Predictor::new(&ENCODER);

#[test]
fn photo_analysis_matches_both_frozen_references_on_flex() {
    PREDICTOR.check_runtime().unwrap();
}

#[test]
fn photo_analysis_distinguishes_empty_evidence_from_invalid_raster_layout() {
    assert!(
        PREDICTOR
            .analyze([8, 8], &[Vec3::ONE; 64], &[false; 64])
            .unwrap()
            .is_none()
    );
    assert!(
        PREDICTOR
            .analyze([8, 8], &[Vec3::ZERO; 64], &[true; 64])
            .unwrap()
            .is_none()
    );
    assert!(PREDICTOR.analyze([8, 8], &[Vec3::ONE], &[true]).is_err());
}

#[test]
fn residual_compares_expected_colour_to_measured_not_to_gray() {
    let measured = [Some(DVec2::new(0.2, 0.4)), None, Some(DVec2::new(-0.2, 0.))];
    let expected = [
        DVec2::new(0.6, 0.4),
        DVec2::splat(900.),
        DVec2::new(-0.2, 0.2),
    ];
    let vote = residual(expected.into_iter(), &measured).unwrap();
    assert!((vote - DVec2::new(0.2, 0.1)).length() < 1e-14);
    assert!(residual(expected.into_iter(), &[None; 3]).is_none());
}

#[test]
fn common_cast_is_removed_from_rgb_but_retained_in_measurements() {
    let (size, pixels, support) = fixture();
    let gain = crate::color::wb_matrix(crate::color::Balance {
        warmth: 0.26,
        tint: -0.10,
    })
    .unwrap();
    let shifted: Vec<_> = pixels
        .iter()
        .map(|x| (gain * x.as_dvec3()).as_vec3())
        .collect();
    let plain = Photo::new(size, &pixels, &support).unwrap();
    let changed = Photo::new(size, &shifted, &support).unwrap();
    assert_eq!(plain.mask, changed.mask);
    assert_eq!(plain.grid, changed.grid);
    let spread = plain.chroma_spread.unwrap();
    assert!(
        spread > 0.1,
        "the fixture contains spatial colour variation"
    );
    assert!((changed.chroma_spread.unwrap() - spread).abs() < 2e-6);

    // Float32 input and display quantization can differ by one code near a boundary.
    let max_code_shift = plain
        .pixels
        .iter()
        .zip(&changed.pixels)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f32::max);
    assert!(max_code_shift <= 1. / (255. * 0.224) + 1e-6);
    let (red, other) = plain.pixels.split_at(PHOTO_SIDE * PHOTO_SIDE);
    assert!(
        red.iter()
            .zip(other)
            .any(|(&r, &g)| { ((r * 0.229 + 0.485) - (g * 0.224 + 0.456)).abs() > 0.1 })
    );
    for (before, after) in plain.measured.into_iter().zip(changed.measured) {
        if let Some(before) = before {
            assert!((after.unwrap() - before - DVec2::new(0.26, -0.10)).length() < 2e-6);
        }
    }
}

#[test]
fn a_luminance_ramp_on_one_colour_ray_has_no_chroma_spread() {
    let [width, height] = [64, 64];
    let cast = Vec3::new(0.45, 0.4, 0.31);
    let mut pixels: Vec<_> = (0..width * height)
        .map(|index| cast * ((index + 1) as f32 / (width * height) as f32))
        .collect();
    let mut support = vec![true; pixels.len()];
    for i in 0..pixels.len() {
        if i % width >= 48 {
            pixels[i] = Vec3::new(1., 0.1, 0.3);
            support[i] = false;
        }
    }
    // The out-of-support colour must not count. Luminance alone isn't colour evidence.
    let photo = Photo::new([width, height], &pixels, &support).unwrap();
    assert!(photo.chroma_spread.unwrap() < 1e-6);
}

#[test]
fn repeated_or_sparse_sites_cannot_certify_low_chroma() {
    let photo = Photo::new([8, 8], &[Vec3::ONE; 64], &[true; 64]).unwrap();
    assert!(photo.measured.iter().flatten().count() > 32);
    assert_eq!(photo.chroma_spread, None);

    let size = [32, 32];
    let support: Vec<_> = (0..1024).map(|i| i == 0 || i == 1023).collect();
    let photo = Photo::new(size, &[Vec3::ONE; 1024], &support).unwrap();
    assert_eq!(photo.measured.iter().flatten().count(), 2);
    assert_eq!(photo.chroma_spread, None);
}
