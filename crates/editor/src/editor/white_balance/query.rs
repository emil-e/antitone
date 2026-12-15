//! Original-grid WB inputs evaluated through the shared photographic components.

use super::*;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::{
    editor::measurement::query::{FORWARD_RESIDUAL_FLOOR, Samples},
    grade::GradeSettings,
    photographic::stages::grading::Grading,
};
use glam::DVec3;
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) fn baseline(
    gpu: &GpuHandles,
    source: &Arc<DevelopedSource>,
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
    source: &Arc<DevelopedSource>,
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

    let layer = recipe.grade.layers()[input.index];
    let weights = Grading::weight_image(samples.source.clone(), layer)?;
    let mut covered = false;
    samples.read(weights, cancelled, |_, pixel, _| {
        if !pixel[0].is_finite() || !(0. ..=1.).contains(&pixel[0]) {
            return Err(Error::UnusableSample("WB layer has invalid weights"));
        }
        covered |= pixel[0] > 0.;
        Ok(())
    })?;
    if !covered {
        return Err(Error::UnusableSample(
            "WB patch is outside the enabled layer's coverage",
        ));
    }

    let cones = crate::color::ap1_to_cones();
    let white = cones * DVec3::ONE;
    let result = crate::sampling::fit_white_balance_model(
        |coordinates| {
            let mut selected = layer;
            selected.grade = GradeSettings {
                exposure: layer.grade.exposure,
                wb: Balance {
                    warmth: coordinates.x,
                    tint: coordinates.y,
                },
                ..Default::default()
            };

            let mut layers = recipe.grade.layers()[..input.index].to_vec();
            layers.push(selected);
            let mut candidate = recipe.clone();
            candidate.grade = GradingSnapshot::new(layers)?;
            let graded = samples.graded(&gpu.evaluation.device().limits(), &candidate)?;

            let response = cones * samples.mean(graded, cancelled)?;
            if !response.is_finite() || response.min_element() <= 0. {
                return Err(Error::UnusableSample(
                    "WB patch has invalid Bradford cone responses",
                ));
            }

            Ok(crate::color::opponent_coordinates((white / response).ln()))
        },
        Balance::default(),
        // Packed parameters and evaluated pixels are f32. Below this chromatic residual the
        // forward model can plateau even while the f64 solver continues proposing steps.
        FORWARD_RESIDUAL_FLOOR,
    );

    if cancelled() {
        return Err(Error::Cancelled);
    }

    result
}
