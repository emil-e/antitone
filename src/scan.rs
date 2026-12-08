//! Photographic interpretation and measurements over physical source pixels.
use crate::{Error, raw::Rect};
pub use antitone_source::{CameraIdentity, CameraPixels, DevelopedSource};
use glam::{DMat3, DVec3};
use std::sync::Arc;

type Result<T> = std::result::Result<T, Error>;

#[cfg(feature = "project")]
mod analysis;
#[cfg(feature = "project")]
pub use analysis::AnalysisInput;
#[cfg(all(feature = "project", test))]
pub use analysis::AnalysisWindow;
mod image_source;
pub use image_source::{ImageIdentity, ImageSource};

#[cfg(all(test, feature = "project"))]
mod source_scale_tests;

#[cfg(all(test, feature = "gpu"))]
pub(crate) fn tile_region(
    source: &DevelopedSource,
    area: Rect,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<Vec<[f32; 4]>> {
    source.validate_area(area)?;
    if width == 0 || height == 0 || x >= area.width || y >= area.height {
        return Err(Error::InvalidParameter("invalid source tile"));
    }
    let mut pixels = vec![[0.; 4]; width as usize * height as usize];
    source.camera_image()?.copy_samples(
        Rect {
            x: area.x + x,
            y: area.y + y,
            width: width.min(area.width - x),
            height: height.min(area.height - y),
        },
        &mut pixels,
        width as usize,
    )?;
    Ok(pixels)
}
