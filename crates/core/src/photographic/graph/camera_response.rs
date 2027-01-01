//! Measured colour densities and ungraded working positives on supplied camera-light grids.

use super::*;
use crate::{
    photographic::stages::interpretation::{InputTransform, operation},
    processing::{Calibration, CaptureSetup, InputBasis, NegativeInput},
};
#[cfg(test)]
use glam::DMat3;

#[cfg(test)]
mod tests;

/// Scanner-corrected colour densities before gamma balance and record separation.
pub fn corrected_densities(
    camera: Value,
    calibration: Calibration,
    capture_setup: CaptureSetup,
    basis: impl Into<InputBasis>,
) -> Result<Value, Error> {
    operation::corrected_densities(camera, calibration, capture_setup, basis.into())
}

/// The interpreted working positive before exposure, white balance or grading.
pub fn positive(
    camera: Value,
    negative: NegativeInput,
    basis: impl Into<InputBasis>,
) -> Result<Value, Error> {
    InputTransform::new(negative, basis)?.positive(camera)
}
