//! Camera response, conversion to working light, and source inspection.

/// Full-precision transform identity for photographic operations.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Basis(glam::DMat3);

impl std::hash::Hash for Basis {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for coefficient in self.0.to_cols_array() {
            crate::float_hash::f64(coefficient, state);
        }
    }
}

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
    capture_setup: crate::processing::CaptureSetup,
    basis: crate::processing::InputBasis,
) -> Result<glam::DMat3, crate::Error> {
    let scanner = scanner::Scanner::new(capture_setup, basis)?;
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
