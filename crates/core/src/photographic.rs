//! Camera inputs, photographic stages, and graph composition.
#[cfg(feature = "gpu")]
pub mod camera;
#[cfg(feature = "gpu")]
pub mod graph;
#[cfg(feature = "gpu")]
pub mod parameters;
#[cfg(feature = "gpu")]
pub(crate) mod raster;
pub mod stages;

#[cfg(all(test, feature = "gpu"))]
mod gpu_tests;
#[cfg(all(test, feature = "gpu"))]
#[path = "../../../tests/support/photographic_reference.rs"]
mod reference;
#[cfg(all(test, feature = "gpu"))]
pub(crate) mod test_inputs;
#[cfg(all(test, feature = "gpu", feature = "render"))]
pub(crate) mod test_support;

pub use stages::grading::Grade;
