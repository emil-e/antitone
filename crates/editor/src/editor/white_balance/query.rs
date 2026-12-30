//! Original-grid WB inputs evaluated through the shared photographic components.

use super::*;
use crate::editor::measurement::query::Samples;
use crate::photographic::stages::flat_field::GpuFlatField;
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) fn baseline(
    gpu: &GpuHandles,
    source: &CapturedSource,
    reference: Option<&ReferenceExposure>,
    field: Option<Arc<GpuFlatField>>,
    coverage: Coverage,
    input: crate::image_recipe::ImageRecipe,
    cancelled: &dyn Fn() -> bool,
) -> Result<Balance, Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let input = input.with_acquired_reference(source, reference)?;
    let samples = Samples::new(gpu, source, field, coverage, cancelled)?;

    let roll = samples.baseline(&input)?;
    crate::color::neutral_film_wb(samples.mean(roll, cancelled)?)
}

pub(super) fn layer(
    gpu: &GpuHandles,
    source: &CapturedSource,
    reference: Option<&ReferenceExposure>,
    field: Option<Arc<GpuFlatField>>,
    coverage: Coverage,
    input: LayerInput,
    cancelled: &dyn Fn() -> bool,
) -> Result<Balance, Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let recipe = input.recipe.with_acquired_reference(source, reference)?;
    let samples = Samples::new(gpu, source, field, coverage, cancelled)?;

    let upstream = samples.graded(&recipe)?;
    crate::color::neutral_wb(samples.mean(upstream, cancelled)?)
}
