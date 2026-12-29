use glam::{DMat2, DVec2, DVec3};

use crate::Error;
use crate::color::{Balance, ap1_to_cones, neutral_wb, opponent_coordinates};

pub const FIT_RESIDUAL_TOLERANCE: f64 = 1e-9;
const DERIVATIVE_STEP: f64 = 1e-5;
const MIN_JACOBIAN_DETERMINANT: f64 = 1e-9;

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

/// Fit the selected layer's WB before its contrast/saturation, using each sample's
/// effective layer weight. Samples contain exposed upstream AP1, patch area and layer weight.
pub fn adjustment_layer_white_balance(pixels: &[(DVec3, f64, f64)]) -> Result<Balance, Error> {
    weighted_mean_iter(pixels.iter().map(|&(rgb, area, _)| Ok((rgb, area))))?;
    if pixels
        .iter()
        .any(|&(_, _, weight)| !weight.is_finite() || !(0. ..=1.).contains(&weight))
    {
        return Err(Error::InvalidParameter(
            "WB layer weights must be within 0..1",
        ));
    }
    if !pixels
        .iter()
        .any(|&(_, area, weight)| area > 0. && weight > 0.)
    {
        return Err(Error::UnusableSample(
            "WB patch is outside the enabled layer's coverage",
        ));
    }
    let cones = ap1_to_cones();
    let white = cones * DVec3::ONE;
    let samples: Vec<_> = pixels
        .iter()
        .map(|&(rgb, area, weight)| (cones * rgb * area, weight))
        .collect();
    fit_white_balance_model(
        |coordinates| {
            let offsets = Balance {
                warmth: coordinates.x,
                tint: coordinates.y,
            }
            .offsets()?;
            let sample: DVec3 = samples
                .iter()
                .map(|&(rgb, weight)| rgb * (offsets * weight).exp())
                .sum();
            if !sample.is_finite() || sample.min_element() <= 0. {
                return Err(Error::UnusableSample(
                    "WB patch has invalid Bradford cone responses",
                ));
            }
            Ok(opponent_coordinates((white / sample).ln()))
        },
        Balance::default(),
        16. * f64::EPSILON,
    )
}

/// Fit balance against a supplied forward-model residual. The absolute residual floor accounts
/// for quantization in that model, independently of the Jacobian's relative conditioning.
pub fn fit_white_balance_model(
    residual: impl Fn(DVec2) -> Result<DVec2, Error>,
    initial: Balance,
    residual_floor: f64,
) -> Result<Balance, Error> {
    fit_balance(residual, initial, residual_floor)
}

pub fn white_balance_weighted(pixels: &[(DVec3, f64)]) -> Result<Balance, Error> {
    neutral_wb(weighted_mean(pixels)?)
}

/// Samples are positive-image AP1 working RGB before the balance being fitted.
pub fn white_balance(pixels_before_wb: &[DVec3]) -> Result<Balance, Error> {
    neutral_wb(mean(pixels_before_wb)?)
}

fn fit_balance(
    residual: impl Fn(DVec2) -> Result<DVec2, Error>,
    initial: Balance,
    numerical_floor: f64,
) -> Result<Balance, Error> {
    let mut x = DVec2::new(initial.warmth, initial.tint);
    for _ in 0..32 {
        let r = residual(x)?;
        if numerical_floor != 0. && r.length() <= numerical_floor {
            return Ok(Balance {
                warmth: x.x,
                tint: x.y,
            });
        }
        let mut jacobian = DMat2::ZERO;
        for axis in 0..2 {
            let mut lo = x;
            let mut hi = x;
            lo[axis] = (x[axis] - DERIVATIVE_STEP).max(-1.0);
            hi[axis] = (x[axis] + DERIVATIVE_STEP).min(1.0);
            *jacobian.col_mut(axis) = (residual(hi)? - residual(lo)?) / (hi[axis] - lo[axis]);
        }
        // Small but well-conditioned responses are normal near the edge of a layer mask.
        let scale = jacobian
            .to_cols_array()
            .into_iter()
            .map(f64::abs)
            .fold(0., f64::max);
        if !scale.is_finite() || scale == 0. {
            return Err(Error::UnusableSample(
                "neutral patch has insufficient correction information",
            ));
        }
        jacobian /= scale;
        let det = jacobian.determinant();
        if !jacobian.is_finite() || !det.is_finite() || det.abs() < MIN_JACOBIAN_DETERMINANT {
            return Err(Error::UnusableSample(
                "neutral patch has insufficient correction information",
            ));
        }
        if r.length() <= FIT_RESIDUAL_TOLERANCE * scale + numerical_floor {
            return Ok(Balance {
                warmth: x.x,
                tint: x.y,
            });
        }
        let delta = jacobian.inverse() * (r / scale);
        let mut accepted = false;
        for attempt in 0..16 {
            let step = 0.5_f64.powi(attempt);
            let candidate = x - step * delta;
            if !candidate.is_finite() || candidate.abs().max_element() > 1.0 {
                continue;
            }
            if let Ok(candidate_residual) = residual(candidate)
                && candidate_residual.length() < r.length()
            {
                x = candidate;
                accepted = true;
                break;
            }
        }
        if !accepted {
            return Err(Error::UnusableSample(
                "no usable neutral correction within the control range",
            ));
        }
    }
    Err(Error::UnusableSample("neutral fit did not converge"))
}
