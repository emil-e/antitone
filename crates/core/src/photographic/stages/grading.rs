//! Film baseline and adjustment layers, from scalar controls to image operations.

mod contrast;
mod scalar;

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub use scalar::CONTRAST_RANGE;
pub use scalar::{BaselineTransform, Grade};

#[cfg(feature = "gpu")]
mod dynamic_range;
#[cfg(feature = "gpu")]
mod graph;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod graph_tests;
#[cfg(feature = "gpu")]
mod operation;
#[cfg(feature = "gpu")]
pub use operation::Grading;
#[cfg(all(test, feature = "gpu"))]
pub(crate) use operation::{AdjustmentLayerContext, AdjustmentLayerParameters};
