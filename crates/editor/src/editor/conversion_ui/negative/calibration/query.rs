//! Calibration queries use corrected camera light on the original sample grid.

use crate::{
    Error,
    color::Balance,
    coverage::Coverage,
    editor::{GpuHandles, measurement::query::Samples, source},
    processing::{Calibration, CaptureSetup, corrected_densities},
    roll_analysis::balance_from_spans,
};
use glam::DVec3;

pub(in crate::editor::conversion_ui) struct Reference {
    pub(in crate::editor::conversion_ui) mean: DVec3,
    scan_basis: crate::processing::InputBasis,
}

pub(in crate::editor::conversion_ui) fn reference(
    gpu: &GpuHandles,
    context: &source::Context,
    coverage: Coverage,
    cancelled: &dyn Fn() -> bool,
) -> Result<Reference, Error> {
    let source = context.recipe();
    let samples = Samples::new(gpu, &source, coverage, cancelled)?;
    let light = source.original(&context.pixels, context.correction.gpu()?)?;
    let mean = samples.mean(light, cancelled)?;
    if mean.min_element() <= 0. {
        return Err(Error::UnusableSample(
            "reference mean must be positive in every channel",
        ));
    }

    Ok(Reference {
        mean,
        scan_basis: source.scan_basis(),
    })
}

impl Reference {
    pub(in crate::editor::conversion_ui) fn span_balance(
        &self,
        calibration: Calibration,
        setup: CaptureSetup,
    ) -> Result<Balance, Error> {
        let spans = corrected_densities(self.mean, calibration, setup, self.scan_basis)?;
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
}
