//! Camera response, conversion to working light, and source inspection.

mod model;
mod scanner;
pub use model::{InputPipeline, InvertedPixel, corrected_densities, gamma_pivot_wb};

/// Linear response of film records to signed scanner density at clear film,
/// before fitting Gamma Balance.
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) fn record_density_slope(
    illumination: crate::processing::Illumination,
    camera_to_ap1: glam::DMat3,
) -> Result<glam::DMat3, crate::Error> {
    crate::capture::validate_camera_matrix(camera_to_ap1)?;
    let scanner = scanner::Scanner::new(illumination, camera_to_ap1)?;
    Ok(crate::processing::film_basis::K_DENSITY * scanner.slope_at_base())
}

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
