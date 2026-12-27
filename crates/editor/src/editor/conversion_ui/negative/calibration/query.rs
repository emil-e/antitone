//! Calibration queries use corrected camera light on the original sample grid.

use crate::color::Balance;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::{
    Error,
    coverage::Coverage,
    editor::{GpuHandles, measurement::query::Samples},
    processing::{Calibration, Illumination, corrected_densities},
    roll_analysis::balance_from_spans,
    scan::DevelopedSource,
};
use glam::DVec3;
use std::sync::Arc;

pub(in crate::editor::conversion_ui) fn reference(
    gpu: &GpuHandles,
    source: &Arc<DevelopedSource>,
    field: Option<Arc<GpuFlatField>>,
    coverage: Coverage,
    cancelled: &dyn Fn() -> bool,
) -> Result<DVec3, Error> {
    let samples = Samples::new(gpu, source, field, coverage, cancelled)?;
    let mean = samples.mean(samples.camera_light()?, cancelled)?;
    if mean.min_element() <= 0. {
        return Err(Error::UnusableSample(
            "reference mean must be positive in every channel",
        ));
    }

    Ok(mean)
}

pub(in crate::editor::conversion_ui) fn span_balance(
    patch: DVec3,
    calibration: Calibration,
    light: Illumination,
    camera_to_ap1: glam::DMat3,
) -> Result<Balance, Error> {
    let spans = corrected_densities(patch, calibration, light, camera_to_ap1)?;
    balance_from_spans(spans)
        .map_err(|_| {
            Error::UnusableSample(
                "choose a patch distinctly denser than film base in every channel",
            )
        })?
        .ok_or(Error::UnusableSample(
            "patch implies a gamma balance outside the supported range",
        ))
}
