//! Measure illumination support and camera-RGB gains from uncorrected developed pixels.
use super::{FlatField, propose_support};
use crate::{Error, color::AP1_TO_XYZ, geometry::SourceRegion};
use crate::{
    evaluation::{Context, Value},
    geometry::source_region,
    gpu::submission::Queue,
    photographic::camera::measurement,
};

/// Propose the central illuminated rectangle from the uncorrected reference.
pub fn suggest_from_light(
    context: &Context,
    queue: &Queue,
    light: Value,
    unity_to_ap1: glam::DMat3,
    cancelled: impl Fn() -> bool,
) -> Result<Option<SourceRegion>, Error> {
    let area = source_region(light.domain().finite()?)?;
    crate::capture::validate_camera_matrix(unity_to_ap1)?;
    let [width, height] = measurement::size(area);
    let size = [width as usize, height as usize];
    let luminance = (AP1_TO_XYZ * unity_to_ap1).row(1);
    let values: Vec<_> = measurement::read(context, queue, light, area, cancelled)?
        .into_iter()
        .map(|mean| luminance.dot(mean))
        .collect();
    let center = values[(size[1] / 2) * size[0] + size[0] / 2];
    let edge = |i: usize, length: u32, cells: u32| {
        (i as f64 * f64::from(length) / f64::from(cells)).round() as u32
    };
    Ok(
        propose_support(&values, size, center).map(|[left, top, right, bottom]| {
            let [x, end_x] = [left, right].map(|i| edge(i, area.width, width));
            let [y, end_y] = [top, bottom].map(|i| edge(i, area.height, height));
            SourceRegion::from([area.x + x, area.y + y, end_x - x, end_y - y])
        }),
    )
}

/// Estimate residual illumination after the same optical development used by the scans.
pub fn estimate_from_light(
    context: &Context,
    queue: &Queue,
    light: Value,
    region: SourceRegion,
    cancelled: impl Fn() -> bool,
) -> Result<FlatField, Error> {
    let area = source_region(light.domain().finite()?)?;
    let size = measurement::size(region).map(|n| n as usize);
    if size.iter().any(|n| *n < 7) {
        return Err(Error::UnusableSample("flat-field support is too narrow"));
    }
    let means = measurement::read(context, queue, light, region, cancelled)?;
    FlatField::estimate(
        [region.x, region.y, region.width, region.height],
        size,
        &means,
        [
            f64::from(area.x) + f64::from(area.width) / 2.,
            f64::from(area.y) + f64::from(area.height) / 2.,
        ],
    )
}
