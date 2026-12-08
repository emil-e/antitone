//! Scalar original-grid measurements from explicitly supplied camera light and correction.

use crate::{
    Error,
    coverage::Coverage,
    flat_field::{FlatField, sample_camera_light},
    raw::Rect,
    scan::DevelopedSource,
};
use glam::{DMat3, DVec3};

/// Mean corrected camera light in a rectangular calibration patch.
pub fn reference(
    source: &DevelopedSource,
    correction: Option<&FlatField>,
    region: Rect,
) -> Result<DVec3, Error> {
    source.validate_area(region)?;
    let mean = if correction.is_some() {
        let mut sum = DVec3::ZERO;
        for y in region.y..region.y + region.height {
            for x in region.x..region.x + region.width {
                sum += sample_camera_light(source, correction, [x, y])?;
            }
        }
        sum / (f64::from(region.width) * f64::from(region.height))
    } else {
        sample_mean(&source.camera_image()?, region, DMat3::IDENTITY)?
    };
    require_positive(mean)
}

/// Mean corrected camera light weighted by the patch's coverage of each original pixel.
pub fn reference_coverage(
    source: &DevelopedSource,
    correction: Option<&FlatField>,
    coverage: Coverage,
) -> Result<DVec3, Error> {
    if let Some(region) = coverage.exact_rectangle(source.area()) {
        return reference(source, correction, region);
    }
    require_positive(super::weighted_mean_iter(
        coverage.pixels(source.area())?.map(|(point, weight)| {
            sample_camera_light(source, correction, point).map(|pixel| (pixel, weight))
        }),
    )?)
}

/// Mean a patch by rows, after applying its colour transform to each sample.
pub fn sample_mean(
    image: &crate::raw::Developed<'_>,
    area: Rect,
    matrix: DMat3,
) -> Result<DVec3, Error> {
    if area.width == 0
        || area.height == 0
        || area
            .x
            .checked_add(area.width)
            .is_none_or(|v| v > image.width)
        || area
            .y
            .checked_add(area.height)
            .is_none_or(|v| v > image.height)
    {
        return Err(Error::Raw(
            "sampling rectangle outside developed image".into(),
        ));
    }
    let mut rows = Vec::with_capacity(area.height as usize);
    for y in area.y..area.y + area.height {
        let mut row = Vec::with_capacity(area.width as usize);
        for x in area.x..area.x + area.width {
            row.push(matrix * image.pixel(x, y)?);
        }
        rows.push(crate::sampling::mean(&row)?);
    }
    crate::sampling::mean(&rows)
}

fn require_positive(mean: DVec3) -> Result<DVec3, Error> {
    if !mean.is_finite() || mean.min_element() <= 0. {
        return Err(Error::UnusableSample(
            "reference mean must be finite and positive in every channel",
        ));
    }
    Ok(mean)
}
