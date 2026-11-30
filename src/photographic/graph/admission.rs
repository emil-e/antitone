//! Validate captured photographic controls and resource layouts before execution.

use crate::{
    Error,
    adjustment_layers::AdjustmentLayerSnapshot,
    geometry::SourceRegion,
    photographic::parameters::ProcessingParameters,
    photographic::stages::{grading::Grading, interpretation::InputTransform},
    processing::{InputInterpretation, RollSettings},
};
use glam::DMat3;

pub fn prepare(
    limits: &wgpu::Limits,
    input: impl Into<InputInterpretation>,
    roll: RollSettings,
    layers: &AdjustmentLayerSnapshot,
    matrix: DMat3,
    area: SourceRegion,
) -> Result<ProcessingParameters, Error> {
    let input = input.into();
    let area = area.validate()?;
    InputTransform::new(input, matrix)?;
    ProcessingParameters::interpret(input, RollSettings::default(), matrix)?;
    Grading::validate(limits, roll, layers, area)?;
    ProcessingParameters::interpret(input, roll, matrix)
}
