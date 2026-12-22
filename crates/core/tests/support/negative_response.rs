use antitone::processing::{Illumination, NegativeInput};
use glam::{DMat3, DVec3};
use std::f64::consts::{LN_10, PI, SQRT_2};

// Reflected-light meter (K = 12.5), ideal lens, ISO 5800 speed point.
pub const SPEED_LIGHT: f64 = 0.18 * 4. * SQRT_2 / (PI * 12.5);

// Identity-camera study projection: invert the pooled forward response
// J_camera × inv(J_APD), then normalize on the independently fitted neutral
// ramp. The three unit-density probes are the columns below.
pub const NARROW: DMat3 = DMat3::from_cols(
    DVec3::new(
        1.0963734288351272,
        0.010052601408738438,
        0.0047395266711046085,
    ),
    DVec3::new(
        -0.0033847695258438105,
        1.039613092317479,
        0.01620562801515644,
    ),
    DVec3::new(
        -0.014378308486435336,
        -0.04209248269978469,
        0.9071591703427526,
    ),
);

// Paired density and linear-light bases of the K still-film fit.
const RECORDS: DMat3 = DMat3::from_cols(
    DVec3::new(0.755262436540, 0.070687164205, 0.087060952176),
    DVec3::new(0.211843677639, 0.941641958692, 0.152757013177),
    DVec3::new(0.032893885821, -0.012329122897, 0.760182034646),
);
pub const TO_AP1: DMat3 = DMat3::from_cols(
    DVec3::new(0.978322306662, 0.093509193624, 0.027558107403),
    DVec3::new(0.006519741918, 0.915666496029, 0.049209006107),
    DVec3::new(0.015160100580, -0.009174692846, 0.923222909375),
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
