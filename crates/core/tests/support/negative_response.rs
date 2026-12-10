use antitone::processing::NegativeInput;
use glam::DVec3;
use std::f64::consts::{LN_10, PI, SQRT_2};

// Reflected-light meter (K = 12.5), ideal lens, ISO 5800 speed point.
pub const GRAY_TO_SPEED_EXPOSURE: f64 = PI * 12.5 / (4. * SQRT_2);

/// Construct synthetic camera transmissions in the analytic, pre-tail response domain.
pub fn scan_for_positive(negative: NegativeInput, positive: DVec3) -> DVec3 {
    let toe = negative.response.toe;
    let shoulder = negative.response.shoulder / LN_10;
    let speed_density = 0.15 * LN_10;
    let speed_exponent = toe * speed_density / (negative.gamma - shoulder * speed_density);
    let scale = speed_exponent.exp_m1().powf(1. / toe) * GRAY_TO_SPEED_EXPOSURE / 0.18;
    let gammas = negative.channel_gammas().unwrap();
    DVec3::from_array(std::array::from_fn(|c| {
        let light = positive[c] * scale;
        let exponent = (light.signum() * light.abs().powf(toe)).ln_1p();
        let density = gammas[c] * exponent / (toe + shoulder * exponent);
        negative.calibration.dmin[c] * (-density).exp()
    }))
}
