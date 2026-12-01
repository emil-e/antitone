use antitone::Error;
use glam::DVec3;

#[path = "oklab.rs"]
pub mod oklab;

pub(super) type Result<T> = std::result::Result<T, Error>;

pub(super) fn finite(rgb: DVec3) -> Result<DVec3> {
    if rgb.is_finite() {
        Ok(rgb)
    } else {
        Err(Error::NumericalOverflow)
    }
}

pub(super) fn parameter(value: f64, low: f64, high: f64) -> Result<()> {
    if value.is_finite() && (low..=high).contains(&value) {
        Ok(())
    } else {
        Err(Error::InvalidParameter("outside declared reference range"))
    }
}

pub fn saturation(rgb: DVec3, amount: f64, vibrance: f64) -> Result<DVec3> {
    finite(rgb)?;
    parameter(amount, 0., 2.)?;
    parameter(vibrance, -1., 1.)?;
    if amount == 1. && vibrance == 0. || rgb.x == rgb.y && rgb.y == rgb.z {
        return Ok(rgb);
    }
    let mut lab = oklab::to_oklab(rgb);
    let relative = lab.x * lab.x / 16.;
    let denominator = relative + lab.y * lab.y + lab.z * lab.z;
    let weight = if denominator == 0. {
        0.
    } else {
        relative / denominator
    };
    let gain = amount * (1. + vibrance * weight);
    lab.y *= gain;
    lab.z *= gain;
    finite(oklab::from_oklab(lab))
}
