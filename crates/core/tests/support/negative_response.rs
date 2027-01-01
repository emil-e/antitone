use antitone::processing::{Illumination, NegativeInput};
use glam::{DMat3, DVec3};
use std::f64::consts::{LN_10, PI, SQRT_2};

// Reflected-light meter (K = 12.5), ideal lens, ISO 5800 speed point.
pub const SPEED_LIGHT: f64 = 0.18 * 4. * SQRT_2 / (PI * 12.5);

// Identity camera, simultaneous RGB projection from the offline training bank.
// This is the forward observation, independent of the runtime inverse.
fn narrowband([r, g, b]: [f64; 3]) -> DVec3 {
    let sensor = [
        [0.7974618569758843, 0.0978908275552737, 0.057172122277867034],
        [0.05116407497627991, 0.7895661965163278, 0.10149410824182395],
        [
            0.0023322934473186075,
            0.0873969764063875,
            0.8521768014918822,
        ],
        [
            0.0043932625851202355,
            -0.10939540185490736,
            -0.0710260807363344,
        ],
        [
            -0.02471920595867584,
            -0.18121501944114288,
            -0.11542079986598427,
        ],
        [
            -0.000984716617046761,
            -0.053659336048832405,
            -0.19439605787025582,
        ],
        [
            0.03838964389879084,
            0.23402513596938496,
            0.03125815750905286,
        ],
        [
            -0.0010821154816974268,
            0.08062730185493042,
            0.21831926293204218,
        ],
        [
            0.002417164601590879,
            0.023393651545282702,
            0.1292446204001242,
        ],
    ];
    let terms = [r, g, b, r * r, g * g, b * b, r * g, g * b, b * r];
    terms
        .into_iter()
        .zip(sensor)
        .map(|(a, rgb)| DVec3::from_array(rgb) * a)
        .sum()
}

// Keep the offline fit's row orientation to catch transposition when installing the Rust columns.
const RECORDS: DMat3 = DMat3::from_rows(
    DVec3::new(0.7084650638051089, 0.25339429397080737, 0.03814064222408373),
    DVec3::new(0.04662731295410887, 0.9481622885178074, 0.00521039852908373),
    DVec3::new(0.04782292776510887, 0.16753290039080737, 0.7846441718440837),
);
pub const TO_AP1: DMat3 = DMat3::from_rows(
    DVec3::new(
        0.9718987621393537,
        0.041696456095660514,
        -0.013593069075014199,
    ),
    DVec3::new(0.06828003888735368, 0.9910402770356606, -0.0593193191170142),
    DVec3::new(
        -0.0002964943846463161,
        0.08187705122666052,
        0.9184094660419858,
    ),
);

/// Synthesize a scan from known record exposures, before the highlight tail.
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
    let measured = narrowband(((RECORDS.inverse() * records) * slopes).to_array());
    assert!(measured.min_element() >= 0. && measured.max_element() < 38.);
    negative.calibration.dmin * measured.map(|d| 10_f64.powf(-d))
}
