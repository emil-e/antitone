//! Photographic interpretation and measurements over physical source pixels.
pub use antitone_source::{CameraIdentity, CapturedSource, SourceProxy};

#[cfg(feature = "gpu")]
mod analysis;
#[cfg(feature = "gpu")]
pub use analysis::AnalysisInput;
#[cfg(all(feature = "gpu", any(test, feature = "test-fixtures")))]
mod image_source;
#[cfg(all(feature = "gpu", any(test, feature = "test-fixtures")))]
pub use image_source::{CameraReference, ImageIdentity, ImageSource};

#[cfg(all(test, feature = "project", feature = "gpu"))]
mod source_scale_tests;

#[cfg(all(test, feature = "gpu"))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn tile_region(
    source: &CapturedSource,
    area: crate::raw::Rect,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    context: &crate::evaluation::Context,
    queue: &crate::gpu::submission::Queue,
) -> Result<Vec<[f32; 4]>, crate::Error> {
    use crate::{Error, photographic::camera, raw::Rect};
    source.validate_area(area)?;
    if width == 0 || height == 0 || x >= area.width || y >= area.height {
        return Err(Error::InvalidParameter("invalid source tile"));
    }
    let rect = Rect {
        x: area.x + x,
        y: area.y + y,
        width: width.min(area.width - x),
        height: height.min(area.height - y),
    };
    let samples = camera::read(
        context,
        queue,
        camera::camera_source(source)?,
        rect,
        [rect.width, rect.height],
        || false,
    )?;
    if [rect.width, rect.height] == [width, height] {
        return Ok(samples);
    }
    let mut pixels = vec![[0.; 4]; width as usize * height as usize];
    for (dst, src) in pixels
        .chunks_exact_mut(width as usize)
        .zip(samples.chunks_exact(rect.width as usize))
    {
        dst[..src.len()].copy_from_slice(src);
    }
    Ok(pixels)
}
