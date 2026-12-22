//! Measured colour densities and ungraded working positives on supplied camera-light grids.

use super::*;
use crate::{
    photographic::stages::interpretation::{InputTransform, operation},
    processing::{Calibration, Illumination, NegativeInput},
};
use glam::DMat3;

#[cfg(test)]
mod tests;

/// Scanner-corrected colour densities before gamma balance and record separation.
pub fn corrected_densities(
    camera: Value,
    calibration: Calibration,
    illumination: Illumination,
    camera_to_ap1: DMat3,
) -> Result<Value, Error> {
    operation::corrected_densities(camera, calibration, illumination, camera_to_ap1)
}

/// The interpreted working positive before exposure, white balance or grading.
pub fn positive(
    camera: Value,
    negative: NegativeInput,
    camera_to_ap1: DMat3,
) -> Result<Value, Error> {
    InputTransform::new(negative, camera_to_ap1)?.positive(camera)
}
