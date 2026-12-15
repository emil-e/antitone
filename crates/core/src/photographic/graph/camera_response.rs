//! Pointwise native-camera response, shared by gamma picking and statistical model evaluation.

use super::*;
use crate::{photographic::stages::interpretation::InputTransform, processing::NegativeInput};

#[cfg(test)]
mod tests;

pub fn normalized(camera: Value, negative: NegativeInput) -> Result<Value, Error> {
    let program = InputTransform::new(negative, glam::DMat3::IDENTITY)?;
    composition::native_image(camera, Interpretation::Program(program))
}

/// The interpreted working positive before exposure, white balance or grading.
pub fn positive(
    camera: Value,
    negative: NegativeInput,
    camera_to_ap1: glam::DMat3,
) -> Result<Value, Error> {
    let program = InputTransform::new(negative, camera_to_ap1)?;
    composition::interpret_camera(camera, Interpretation::Program(program), camera_to_ap1)
}
