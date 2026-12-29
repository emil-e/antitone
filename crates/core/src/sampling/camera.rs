//! Scalar original-grid measurements from explicitly supplied camera light and correction.

use crate::{
    Error,
    coverage::Coverage,
    evaluation::Context,
    flat_field::FlatField,
    gpu::submission::Queue,
    raw::Rect,
    scan::{CameraReference, CapturedSource},
};
use glam::DVec3;

/// Mean corrected camera light in a rectangular calibration patch.
pub fn reference(
    source: &CapturedSource,
    correction: Option<&FlatField>,
    region: Rect,
    context: &Context,
    queue: &Queue,
) -> Result<DVec3, Error> {
    source.validate_area(region)?;
    let camera = CameraReference::new(source, context, queue)?;
    let mut sum = DVec3::ZERO;
    for y in region.y..region.y + region.height {
        for x in region.x..region.x + region.width {
            sum += camera.corrected(correction, [x, y])?;
        }
    }
    require_positive(sum / (f64::from(region.width) * f64::from(region.height)))
}

/// Mean corrected camera light weighted by the patch's coverage of each original pixel.
pub fn reference_coverage(
    source: &CapturedSource,
    correction: Option<&FlatField>,
    coverage: Coverage,
    context: &Context,
    queue: &Queue,
) -> Result<DVec3, Error> {
    if let Some(region) = coverage.exact_rectangle(source.area()) {
        return reference(source, correction, region, context, queue);
    }
    let camera = CameraReference::new(source, context, queue)?;
    require_positive(super::weighted_mean_iter(
        coverage.pixels(source.area())?.map(|(point, weight)| {
            camera
                .corrected(correction, point)
                .map(|pixel| (pixel, weight))
        }),
    )?)
}

fn require_positive(mean: DVec3) -> Result<DVec3, Error> {
    if !mean.is_finite() || mean.min_element() <= 0. {
        return Err(Error::UnusableSample(
            "reference mean must be finite and positive in every channel",
        ));
    }
    Ok(mean)
}
