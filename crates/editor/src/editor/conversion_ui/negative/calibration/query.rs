//! Calibration queries use corrected camera light on the original sample grid.

use super::*;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::{
    Error,
    coverage::Coverage,
    editor::{GpuHandles, measurement::query::Samples},
    roll_analysis::balance_from_anchors,
    scan::DevelopedSource,
};
use std::sync::Arc;

pub(super) fn reference(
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

pub(super) fn span_balance(dmin: DVec3, patch: DVec3) -> Result<Balance, Error> {
    balance_from_anchors(dmin, patch)
        .map_err(|_| {
            Error::UnusableSample(
                "choose a patch distinctly denser than film base in every channel",
            )
        })?
        .ok_or(Error::UnusableSample(
            "patch implies a gamma balance outside the supported range",
        ))
}
