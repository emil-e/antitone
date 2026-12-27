//! Camera response, conversion to working light, and source inspection.

mod model;
mod scanner;
pub use model::{InputPipeline, InvertedPixel, corrected_densities, gamma_pivot_wb};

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
