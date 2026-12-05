use super::*;
use crate::looks::{
    LookOrigin, authoring,
    spektrafilm::{Model, Paper, Selection},
};
use std::sync::atomic::AtomicBool;

#[test]
fn compression_preserves_strong_records_and_releases_weak_records_from_the_toe() {
    let c = calibration();
    let unaffected = DVec3::new(1., c.knee_ratio, 0.6);
    assert_eq!(c.compress(unaffected), unaffected);
    let black = DVec3::new(-0.2, -1., 0.);
    assert_eq!(c.compress(black), black);

    let records = DVec3::new(1., 0., -0.1);
    let compressed = c.compress(records);
    assert_eq!(compressed.x, 1.);
    assert!(c.floor_ratio < compressed.z && compressed.z < compressed.y);
    assert!(compressed.y < c.knee_ratio);
    assert!((c.compress(records * 8.) - compressed * 8.).length() < 1e-12);

    let step = 1e-6;
    let just_below = c.compress(DVec3::new(1., c.knee_ratio - step, 0.6));
    assert!(((c.knee_ratio - just_below.y) / step - 1.).abs() < 1e-5);
}

#[test]
fn paper_exposure_mixes_signed_offsets_after_compression_and_the_toe() {
    let driver = Driver::new(DVec3::new(-0.09, 0.12, 0.17));
    // Scalar evaluations using the recorded coefficients, a nonneutral paper
    // anchor, and inputs on the compression shoulder, above grey, and at black.
    let samples = [
        ([-0.0026, 0.0418, 0.07097], [0.784588, 0.427419, 0.374192]),
        ([0.256, 0.387, 0.8], [-0.192591, -0.071474, -0.271385]),
        ([-0.04, -0.03, -0.03], [0.874394, 1.084394, 1.134394]),
    ];
    for (input, log_h) in samples {
        let actual = driver.expose(DVec3::from_array(input));
        assert!((actual - DVec3::from_array(log_h)).abs().max_element() < 0.000002);
    }
}

#[test]
fn signed_and_hdr_records_keep_a_finite_response_and_a_monotone_neutral() {
    let driver = Driver::new(DVec3::ZERO);
    let black = driver.expose(DVec3::ZERO);
    assert_eq!(driver.expose(DVec3::splat(-1.)), black);
    assert!((driver.expose(DVec3::splat(1e-10)) - black).length() < 1e-12);

    let mut previous = black;
    for ev in -100..=200 {
        let h = driver.expose(DVec3::splat(2_f64.powf(f64::from(ev) / 8.)));
        assert!(h.is_finite() && h.cmple(previous).all());
        previous = h;
    }
    // Negative AP1 luminance need not mean every exposure record is black.
    let signed = DVec3::new(0.01, -0.05, 0.02);
    assert!((crate::color::AP1_TO_XYZ * signed).y < 0.);
    assert!((black - driver.expose(signed)).max_element() > 1e-4);
    for value in [DVec3::new(-100., 1., 1024.), DVec3::new(1e100, -1e100, 0.)] {
        assert!(driver.expose(value).is_finite());
    }
}

#[test]
fn selecting_paper_only_bakes_the_direct_driver_with_a_neutral_pivot() {
    let cancel = AtomicBool::new(false);
    for paper in Paper::all() {
        let selection = Selection {
            negative: None,
            paper,
        };
        let model = Model::new(selection, &cancel).unwrap();
        let gray = DVec3::splat(reference().gray);
        let h = model.paper_exposure(gray);
        assert!((h - model.paper.positive_gray_log_h).abs().max_element() < 1e-12);
        let asset = model.bake(authoring::DEFAULT_GRID, &cancel).unwrap();
        let LookOrigin::Photochemical {
            generator,
            negative: None,
            ..
        } = asset.origin()
        else {
            panic!("expected a paper-only asset");
        };
        assert!(generator.starts_with("spektrafilm-direct-paper-a-v1:"));
        assert_eq!(asset.origin(), &selection.origin());
        for level in [0.001, 0.01, 0.09, 0.18, 0.36, 1., 4.] {
            let neutral = DVec3::splat(level);
            let density = reference().density(reference().gray) - reference().density(level);
            let expected = model.paper.positive_gray_log_h + DVec3::splat(density);
            assert!((model.paper_exposure(neutral) - expected).length() < 1e-12);
        }
        // A saturated emitter should render brighter than the mixed edge.
        let edge = DVec3::new(0.45, 0.30, 0.34);
        let core = DVec3::new(2.35, 0.36, 0.34);
        let y = crate::color::AP1_TO_XYZ.row(1);
        let render = |input| y.dot(asset.lut().apply(input).unwrap());
        let core_y = render(core);
        for step in 0..16 {
            let mixed = edge.lerp(core, f64::from(step) / 16.);
            assert!(core_y > render(mixed), "{} at step {step}", paper.id());
        }
        assert!(
            (asset.lut().apply(gray).unwrap() - gray)
                .abs()
                .max_element()
                < 0.001
        );
    }
}
