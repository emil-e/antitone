//! Camera input adapters and raster geometry for photographic evaluation.

#[cfg(feature = "gpu")]
pub mod camera;
#[cfg(feature = "gpu")]
pub(crate) mod raster;
