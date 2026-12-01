//! Scalar mathematical checks for signed AP1 grading, not a photographic-output oracle.
#[path = "photographic_reference/colour.rs"]
mod colour;
pub use colour::oklab;
pub use colour::saturation;
use colour::{Result, finite, parameter};
use glam::DVec3;
pub use oklab::{from_oklab, to_oklab};

const FOOT: f64 = 1. / 32768.;
const ZERO: f64 = (9.72 - 16.) / 17.52;
const SLOPE: f64 = 32768. / (17.52 * std::f64::consts::LN_2);

// Published ACEScc positive branches, extended by their tangent below zero.
// https://docs.acescentral.com/encodings/acescc/
pub fn encode(x: f64) -> f64 {
    if x <= 0. {
        ZERO + SLOPE * x
    } else if x < FOOT {
        ((1. / 65536. + x / 2.).log2() + 9.72) / 17.52
    } else {
        (x.log2() + 9.72) / 17.52
    }
}

pub fn decode(q: f64) -> f64 {
    if q <= ZERO {
        (q - ZERO) / SLOPE
    } else if q < (9.72 - 15.) / 17.52 {
        2. * ((q * 17.52 - 9.72).exp2() - 1. / 65536.)
    } else {
        (q * 17.52 - 9.72).exp2()
    }
}

pub fn tone(x: f64, amount: f64, pivot: f64) -> f64 {
    if amount == 1. || x == pivot {
        x
    } else {
        let qp = encode(pivot);
        decode(qp + amount * (encode(x) - qp))
    }
}

pub fn contrast_mix(rgb: DVec3, amount: f64, pivot: f64, preserve: f64) -> Result<DVec3> {
    finite(rgb)?;
    parameter(amount, 0.4, 2.)?;
    parameter(pivot, 0.01, 1.)?;
    parameter(preserve, 0., 1.)?;
    if amount == 1. {
        return Ok(rgb);
    }
    let contrasted = finite(rgb.map(|v| tone(v, amount, pivot)))?;
    if preserve == 0. || rgb.x == rgb.y && rgb.y == rgb.z {
        return Ok(contrasted);
    }
    let original = to_oklab(rgb);
    let graded = to_oklab(contrasted);
    finite(from_oklab(DVec3::new(
        graded.x,
        (1. - preserve) * graded.y + preserve * original.y,
        (1. - preserve) * graded.z + preserve * original.z,
    )))
}
