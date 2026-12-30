use glam::DVec3;

use crate::Error;
use crate::color::{Balance, neutral_wb};

#[cfg(all(feature = "raw", feature = "gpu", any(test, feature = "test-fixtures")))]
pub mod camera;

pub fn mean(pixels: &[DVec3]) -> Result<DVec3, Error> {
    if pixels.is_empty() {
        return Err(Error::UnusableSample("empty patch"));
    }
    let mut sum = DVec3::ZERO;
    for &pixel in pixels {
        if !pixel.is_finite() {
            let channel = pixel
                .to_array()
                .iter()
                .position(|v| !v.is_finite())
                .unwrap();
            return Err(Error::NonFinitePixel { channel });
        }
        sum += pixel;
    }
    let result = sum / pixels.len() as f64;
    if !result.is_finite() {
        return Err(Error::NumericalOverflow);
    }
    Ok(result)
}

pub fn weighted_mean(pixels: &[(DVec3, f64)]) -> Result<DVec3, Error> {
    weighted_mean_iter(pixels.iter().copied().map(Ok))
}

pub fn weighted_mean_iter(
    pixels: impl IntoIterator<Item = Result<(DVec3, f64), Error>>,
) -> Result<DVec3, Error> {
    let mut sum = DVec3::ZERO;
    let mut total = 0.;
    for sample in pixels {
        let (pixel, weight) = sample?;
        if !pixel.is_finite() {
            let channel = pixel
                .to_array()
                .iter()
                .position(|v| !v.is_finite())
                .unwrap();
            return Err(Error::NonFinitePixel { channel });
        }
        if !weight.is_finite() || weight <= 0. {
            return Err(Error::UnusableSample("invalid coverage weight"));
        }
        sum += pixel * weight;
        total += weight;
    }
    if total == 0. {
        return Err(Error::UnusableSample("empty patch"));
    }
    let result = sum / total;
    if !result.is_finite() {
        return Err(Error::NumericalOverflow);
    }
    Ok(result)
}

/// Neutralize the upstream AP1 mean at full strength. Weights are patch areas,
/// independent of the selected layer's mask and strength.
pub fn white_balance_weighted(pixels: &[(DVec3, f64)]) -> Result<Balance, Error> {
    neutral_wb(weighted_mean(pixels)?)
}

/// Neutralize the mean of equally sized upstream AP1 samples at full strength.
pub fn white_balance(pixels_before_wb: &[DVec3]) -> Result<Balance, Error> {
    neutral_wb(mean(pixels_before_wb)?)
}
