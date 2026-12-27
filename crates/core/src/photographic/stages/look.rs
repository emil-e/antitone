//! Apply immutable creative Look assets in ACEScct and return linear AP1.

mod acescct;
mod scalar;
pub(crate) use acescct::{decode, encode};
#[cfg(feature = "project")]
pub(crate) use scalar::tetrahedral;

#[cfg(feature = "gpu")]
mod operation;
#[cfg(all(feature = "gpu", feature = "render"))]
pub use operation::Looks;
#[cfg(feature = "gpu")]
pub use operation::Lut;
#[cfg(all(test, feature = "gpu", feature = "project"))]
pub(crate) use operation::sample_lut;
#[cfg(all(feature = "gpu", feature = "render"))]
pub(crate) use operation::{applied_luts, prewarm_value};
