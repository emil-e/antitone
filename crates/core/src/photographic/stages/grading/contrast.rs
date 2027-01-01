//! ACEScc contrast coordinate relative to encoded zero, with a signed tangent extension.
//! Positive branches follow https://docs.acescentral.com/encodings/acescc/.

use crate::grade::ContrastSettings;

pub(super) const FOOT: f64 = 1. / 32768.;
pub(super) const SCALE: f64 = 17.52;
const LOG_SCALE: f64 = SCALE * std::f64::consts::LN_2;
const SLOPE: f64 = 1. / (FOOT * LOG_SCALE);
const CUT: f64 = 1. / SCALE;

pub(super) fn encode(x: f64) -> f64 {
    if x <= 0. {
        SLOPE * x
    } else if x < FOOT {
        (x / FOOT).ln_1p() / LOG_SCALE
    } else {
        (x.log2() + 16.) / SCALE
    }
}

fn decode(q: f64) -> f64 {
    if q <= 0. {
        q / SLOPE
    } else if q < CUT {
        FOOT * (q * LOG_SCALE).exp_m1()
    } else {
        (q * SCALE - 16.).exp2()
    }
}

/// Linear part of the bend, before the extra reach for expansion.
pub(super) fn linear_bends(settings: ContrastSettings) -> [f64; 2] {
    [settings.toe * 0.8, settings.shoulder * 0.8]
}

pub(super) fn tone(x: f64, settings: ContrastSettings, qp: f64) -> f64 {
    let [toe, shoulder] = linear_bends(settings);
    // A cubic term doubles full expansion without changing sensitivity at zero.
    // Compression stays linear so its limiting slope never drops below 0.2.
    let toe = toe * (1. + (toe.min(0.) / 0.8).powi(2));
    let shoulder = shoulder * (1. + (shoulder.max(0.) / 0.8).powi(2));

    // In the far negative tangent only the combined slope survives rounding.
    // Avoid overflowing the encoded coordinate or its fourth power.
    if x < -1e60 {
        return x * (settings.amount * (1. - toe));
    }

    let q = encode(x);
    let unchanged = settings.amount == 1. || x == settings.pivot;
    let z = if unchanged {
        q
    } else {
        qp + settings.amount * (q - qp)
    };
    let d = z - encode(0.18);
    let bend = if d < 0. { toe } else { shoulder };
    if bend == 0. {
        return if unchanged { x } else { decode(z) };
    }

    // Broad fourth-order departure from middle grey. This width makes the
    // unscaled offset two stops at four stops, without a knee at either point.
    const WIDTH: f64 = 2.069848223477641 / SCALE;
    let offset = (d.powi(4) + WIDTH.powi(4)).sqrt().sqrt() - WIDTH;
    decode(bend.mul_add(offset, z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_coordinate_roundtrips_without_an_interchange_ceiling() {
        for x in [-1e10, -1., -1e-15, 0., 1e-15, FOOT / 2., FOOT, 0.18, 1e10] {
            let actual = decode(encode(x));
            assert!((actual - x).abs() <= 2e-14 * x.abs(), "{x}: {actual}");
        }
    }

    #[test]
    fn negative_tangent_matches_the_positive_foot_at_zero() {
        let h = 1e-12;
        assert_eq!(encode(0.), 0.);
        let left = -encode(-h) / h;
        let right = encode(h) / h;
        assert!((left / right - 1.).abs() < 2e-8);
        let left = -decode(-h) / h;
        let right = decode(h) / h;
        assert!((left / right - 1.).abs() < 2e-8);
    }
}
