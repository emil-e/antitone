use super::*;
use crate::colour_treatments::{
    authoring,
    colour_film::{Model, Paper, Selection},
    storage::Provenance,
};
use std::sync::atomic::AtomicBool;

#[test]
fn signed_and_hdr_records_keep_a_finite_response_and_a_monotone_neutral() {
    let pair = data::catalog()
        .pairs
        .iter()
        .find(|p| p.negative.is_none() && p.paper == Paper::default().id())
        .unwrap();
    let driver = Driver::new(pair).unwrap();
    let black = driver.expose(DVec3::ZERO);
    // Scene zero falls between grid points. All-negative values beyond
    // the domain clip to the darkest vertex, not the interpolated zero.
    assert_eq!(
        driver.expose(DVec3::splat(-1.)),
        driver.expose_node(authoring::DEFAULT_GRID, 0)
    );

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
fn one_neutral_negative_step_exposes_receivers_differently() {
    // Independent APD solve at +2 EV, relative to the pooled grey spectrum.
    // These are signed density coefficients, not amounts of physical dyes.
    let step = DVec3::new(0.34328, 0.37578, 0.36661);
    for (paper, expected) in [
        ("fujifilm_crystal_archive_typeii", [0.4738, 0.4322, 0.4626]),
        ("kodak_portra_endura", [0.4705, 0.4365, 0.4511]),
        ("kodak_2383", [0.4532, 0.4453, 0.4421]),
    ] {
        let pair = data::catalog()
            .pairs
            .iter()
            .find(|p| p.negative.is_none() && p.paper == paper)
            .unwrap();
        let driver = Driver::new(pair).unwrap();
        let change = driver.print(step) - driver.print(DVec3::ZERO);
        let ratio = change.map(|x| 10_f64.powf(x));
        assert!(
            (ratio - DVec3::from_array(expected)).abs().max_element() < 0.0001,
            "{paper}: {ratio:?}"
        );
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
        let asset = model.bake(authoring::DEFAULT_GRID, &cancel).unwrap();
        let Provenance::Photochemical {
            generator,
            negative: None,
            ..
        } = selection.provenance()
        else {
            panic!("expected a paper-only asset");
        };
        assert!(generator.starts_with("antitone-reference-print-apd-v1:"));
        let super::super::Input::Direct(driver) = &model.input else {
            unreachable!()
        };
        // Zero adjustment is the actual printer balance. Applying the fitted
        // inverse to AP1 grey retains its small white residual.
        let pivot = model.paper.positive_gray_log_h;
        assert!((driver.print(DVec3::ZERO) - pivot).abs().max_element() < 1e-8);
        assert!((model.paper_exposure(gray) - pivot).abs().max_element() < 6e-6);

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
