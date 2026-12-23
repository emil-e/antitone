use antitone::processing::{Illumination, NegativeInput};
use glam::{DMat3, DVec3};
use std::f64::consts::{LN_10, PI, SQRT_2};

// Reflected-light meter (K = 12.5), ideal lens, ISO 5800 speed point.
pub const SPEED_LIGHT: f64 = 0.18 * 4. * SQRT_2 / (PI * 12.5);

// Identity-camera projection from the offline study: fit the calibrated
// forward maps, then solve for the three unit-density probes (columns).
pub const NARROW: DMat3 = DMat3::from_cols(
    DVec3::new(
        1.0963712121087068,
        0.010069282402836688,
        0.004739678522658295,
    ),
    DVec3::new(
        -0.0033772229754120385,
        1.0396023150411515,
        0.016192479278358506,
    ),
    DVec3::new(
        -0.014383366452308127,
        -0.04209689262019812,
        0.9071711768634098,
    ),
);

// Rows from the offline restrained S4 fit (scripts/film). Keep the fit's
// orientation here to catch transposition when installing the Rust columns.
const RECORDS: DMat3 = DMat3::from_rows(
    DVec3::new(0.738929420596, 0.231989232241, 0.029081347163),
    DVec3::new(0.077091669745, 0.926757226788, -0.003848896532),
    DVec3::new(0.078287284556, 0.146127838661, 0.775584876783),
);
pub const TO_AP1: DMat3 = DMat3::from_rows(
    DVec3::new(0.990297135388, 0.014524810626, -0.004819796854),
    DVec3::new(0.086678412136, 0.963868631566, -0.050546046896),
    DVec3::new(0.018101878864, 0.054705405757, 0.927182738263),
);

/// Synthesize a scan from known record exposures, before the highlight tail.
/// The narrowband fit is linear in measured density, so we can solve backwards
/// without implementing the white-light characterization or a renderer.
pub fn scan_for_records(negative: NegativeInput, exposure: DVec3) -> DVec3 {
    assert_eq!(
        negative.illumination(),
        Some(Illumination::NarrowbandRgb {})
    );
    let shape = negative.characteristic;
    let speed = 10_f64.powf(shape.toe * 0.15 / (shape.gamma - shape.shoulder * 0.15)) - 1.;
    let records = exposure.map(|e| {
        let q = (speed * (e / SPEED_LIGHT).powf(shape.toe)).ln_1p();
        shape.gamma * q / (shape.toe * LN_10 + shape.shoulder * q)
    });
    let slopes = negative.gamma_balance().offsets().unwrap().exp();
    let measured = NARROW.inverse() * ((RECORDS.inverse() * records) * slopes);
    assert!(measured.min_element() >= 0. && measured.max_element() < 38.);
    negative.calibration.dmin * measured.map(|d| 10_f64.powf(-d))
}
