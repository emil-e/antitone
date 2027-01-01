//! Original-grid WB inputs evaluated through the shared photographic components.

use super::*;
use crate::editor::measurement::query::Samples;
use crate::photographic::{graph, stages::flat_field::GpuFlatField};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) fn baseline(
    gpu: &GpuHandles,
    capture: &impl crate::source_recipe::SourcePixels,
    reference: Option<&ReferenceExposure>,
    field: Option<Arc<GpuFlatField>>,
    coverage: Coverage,
    input: crate::image_recipe::ImageRecipe,
    cancelled: &dyn Fn() -> bool,
) -> Result<Balance, Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }

    let recipe = input.with_acquired_reference(capture, reference)?;
    let source = &recipe.neutral.source;
    let samples = Samples::new(gpu, source, coverage, cancelled)?;
    let light = source.original(capture, field.clone())?;
    let roll = graph::measured_baseline(light, field, &recipe)?;
    crate::color::neutral_film_wb(samples.mean(roll, cancelled)?)
}

pub(super) fn layer(
    gpu: &GpuHandles,
    capture: &impl crate::source_recipe::SourcePixels,
    reference: Option<&ReferenceExposure>,
    field: Option<Arc<GpuFlatField>>,
    coverage: Coverage,
    input: LayerInput,
    cancelled: &dyn Fn() -> bool,
) -> Result<Balance, Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }

    let recipe = input.recipe.with_acquired_reference(capture, reference)?;
    let source = &recipe.neutral.source;
    let samples = Samples::new(gpu, source, coverage, cancelled)?;
    let light = source.original(capture, field.clone())?;
    let upstream = graph::measured_grade(&gpu.evaluation.device().limits(), light, field, &recipe)?;
    crate::color::neutral_wb(samples.mean(upstream, cancelled)?)
}
