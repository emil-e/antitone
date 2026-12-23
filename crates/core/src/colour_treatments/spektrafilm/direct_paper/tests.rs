use super::*;
use crate::colour_treatments::{
    authoring,
    spektrafilm::{Model, Paper, Selection},
    storage::Provenance,
};
use crate::processing::characteristic::Reference;
use std::sync::atomic::AtomicBool;

#[test]
fn signed_and_hdr_records_keep_a_finite_response_and_a_monotone_neutral() {
    let paper = &super::super::data::catalog().paper[Paper::default().0];
    let driver = Driver::new(paper);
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
        let gray = DVec3::splat(0.18);
        let curve = Reference::COLOUR.curve();
        let asset = model.bake(authoring::DEFAULT_GRID, &cancel).unwrap();
        let Provenance::Photochemical {
            generator,
            negative: None,
            ..
        } = selection.provenance()
        else {
            panic!("expected a paper-only asset");
        };
        assert!(generator.starts_with("spektrafilm-direct-paper-apd-v2:"));

        for level in [0.001, 0.01, 0.09, 0.18, 0.36, 1., 4.] {
            let neutral = DVec3::splat(level);
            let density = curve.density(0.18) - curve.density(level);
            let expected = model.paper.positive_gray_log_h + DVec3::splat(density);
            // The fitted paper records retain a small channel-dependent
            // white residual, measured separately in the log-exposure probes.
            assert!(
                (model.paper_exposure(neutral) - expected)
                    .abs()
                    .max_element()
                    < 6e-6
            );
        }
        // Vary exposure alone. The fixture separately follows the varying
        // chromaticity from the mixed edge to this red emitter.
        let core = DVec3::new(2.35, 0.36, 0.34);
        let y = crate::color::AP1_TO_XYZ.row(1);
        let render = |input| y.dot(asset.lut().apply(input).unwrap());
        let ramp = (0..=16).map(|step| render(core * (0.25 + 0.75 * f64::from(step) / 16.)));
        let levels: Vec<_> = ramp.collect();
        assert!(
            levels.windows(2).all(|pair| pair[0] < pair[1]),
            "{}",
            paper.id()
        );
        assert!(
            (asset.lut().apply(gray).unwrap() - gray)
                .abs()
                .max_element()
                < 0.001
        );
    }
}
