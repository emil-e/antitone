//! Camera response, conversion to working light, and source inspection.

mod model;
pub use model::log_ratio;
pub(crate) use model::validate_camera_matrix;
pub use model::{InputPipeline, Inversion, InvertedPixel};

#[cfg(feature = "gpu")]
pub(crate) mod operation;
#[cfg(feature = "gpu")]
mod transform;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) use transform::has_filtered_inspection;
#[cfg(all(feature = "gpu", feature = "render"))]
pub(crate) use transform::inspect_filtered;
#[cfg(feature = "gpu")]
pub use transform::{InputTransform, InspectionView};
