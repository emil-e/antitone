//! Photographic image boundaries and their contracted camera-cell implementations.

use crate::Error;
use crate::evaluation::*;
use crate::photographic::camera::{Mapping, ProcessingSource};
#[cfg(any(test, all(feature = "render", feature = "raw", feature = "project")))]
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::stages::flat_field::{GpuFlatField, operation::apply as camera_image};
use crate::photographic::stages::grading::Grading;
use crate::reconstruction::reconstruct_cells;
use std::sync::Arc;

#[cfg(test)]
pub(crate) mod authoring;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub mod camera_response;
pub(crate) mod composition;
pub(crate) mod operations;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod output_tests;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) mod test_effects;
#[cfg(feature = "render")]
pub use composition::display_output;
pub use composition::original_image;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub use composition::{measured_baseline, measured_grade};
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) mod request;
#[cfg(feature = "render")]
pub(crate) mod resident;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod tests;
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) mod view_source;
use crate::photographic::stages::interpretation::InputTransform;
use operations::{ResidentCamera, validate_camera_range};
#[cfg(feature = "render")]
pub mod prewarm;
#[cfg(test)]
pub mod test_support;

impl InputTransform {
    /// Check the corrected camera-light range and any linear camera conversion.
    /// Film uses the camera basis only to prepare scanner coefficients in f64.
    pub fn validate_range(
        &self,
        field: Option<&GpuFlatField>,
        continuous: bool,
    ) -> Result<(), Error> {
        let matrix = if self.input().is_negative() {
            glam::DMat3::IDENTITY
        } else {
            self.matrix()
        };
        validate_camera_range(matrix, field, continuous)
    }
}

#[cfg(all(test, feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn resident_camera_buffers(image: &Value) -> Vec<wgpu::Buffer> {
    let mut buffers = Vec::new();
    for node in image.ancestors() {
        if let Some(camera) = node.operation_as::<ResidentCamera>()
            && !buffers.contains(&&camera.pixels)
        {
            buffers.push(&camera.pixels);
        }
    }
    buffers.into_iter().cloned().collect()
}

#[cfg(all(test, feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn input_transform(
    image: &Value,
) -> Result<Option<crate::photographic::stages::interpretation::InputTransform>, Error> {
    let mut captured = None;
    for node in image.ancestors() {
        if let Some(program) = node.parameters::<InputTransform>() {
            if captured.as_ref().is_some_and(|prior| prior != program) {
                return Err(Error::InvalidParameter(
                    "calculation mixes source interpretations",
                ));
            }
            captured = Some(program.clone());
        }
    }
    Ok(captured)
}

/// Individually selected original cells, retaining their physical correction coordinates.
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub fn camera_samples(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    positions: &[[u32; 2]],
) -> Result<Value, Error> {
    camera_patches(source, field, positions, [1, 1])
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
fn camera_patches(
    source: Value,
    field: Option<Arc<GpuFlatField>>,
    origins: &[[u32; 2]],
    patch: [u32; 2],
) -> Result<Value, Error> {
    let height = u32::try_from(origins.len())
        .ok()
        .and_then(|count| count.checked_mul(patch[1]))
        .filter(|height| *height > 0)
        .ok_or(Error::InvalidParameter("invalid camera footprint batch"))?;

    if source.domain().bounds != Some(CellRegion::new([0, 0], [patch[0], height]))
        || source.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2])
    {
        return Err(Error::InvalidParameter(
            "camera footprints require an original-cell index grid",
        ));
    }

    validate_camera_range(glam::DMat3::IDENTITY, field.as_deref(), true)?;
    crate::photographic::stages::flat_field::gathered(source, field.as_deref(), origins, patch)
}

/// Corrected original camera light, excluding interpretation and recorded positive exposure.
pub fn camera_light(source: Value, field: Option<Arc<GpuFlatField>>) -> Result<Value, Error> {
    if source.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
        return Err(Error::InvalidParameter(
            "camera-light conversion requires original camera cells",
        ));
    }

    validate_camera_range(glam::DMat3::IDENTITY, field.as_deref(), true)?;
    Ok(camera_image(source, field, Mapping::Originals))
}

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
fn view_domain(frame: crate::frame_raster::FrameRaster, coverage: u32) -> Domain {
    Domain {
        bounds: Some(CellRegion::new([0, 0], frame.output)),
        grid: Grid {
            coverage,
            ..Grid::from(frame)
        },
    }
}
