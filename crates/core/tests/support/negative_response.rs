use antitone::processing::{Illumination, NegativeInput};
use glam::{DMat3, DVec3};
use std::f64::consts::{LN_10, PI, SQRT_2};

// Reflected-light meter (K = 12.5), ideal lens, ISO 5800 speed point.
pub const SPEED_LIGHT: f64 = 0.18 * 4. * SQRT_2 / (PI * 12.5);

// Identity camera, narrowband RGB projection from the offline training bank.
// This is the forward observation, independent of the runtime inverse.
fn narrowband([r, g, b]: [f64; 3]) -> DVec3 {
    let sensor = [
        [
            0.7852393571813493,
            -0.019830873898103868,
            -0.007495272021671082,
        ],
        [
            0.026716666304512006,
            0.9773301677946499,
            -0.007192500734885361,
        ],
        [0.0005431270078218467, 0.0247272556815446, 1.036590862832541],
        [
            0.028476281230869958,
            -0.008929074311869097,
            0.0010563228962340303,
        ],
        [
            0.0029162967069584745,
            -0.03083598997512806,
            -0.002848859792033441,
        ],
        [
            0.0006853033138533701,
            0.011272055139418001,
            0.0016787940747038134,
        ],
        [
            -0.013343800711555583,
            0.03556423874854599,
            -0.0022755263091783834,
        ],
        [
            -0.0009649939768377748,
            -0.019746654318213968,
            0.011619902335858693,
        ],
        [
            -0.0006651758552250433,
            -0.0006777296397545184,
            -0.005719862730832642,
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
