// Debug test codegen can exhaust the default budget tracing wgpu's recursive resource types.
#![cfg_attr(test, recursion_limit = "256")]

#[cfg(feature = "dng-sdk")]
pub use antitone_raw::dng;

#[cfg(all(test, feature = "ocio-reference"))]
#[path = "../../../tests/support/ocio.rs"]
mod ocio;
#[cfg(all(test, feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/reference_export.rs"]
mod reference_export;

#[cfg(test)]
extern crate self as antitone;

pub mod adjustment_layers;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[path = "../../../tests/support/authored_operations.rs"]
mod authored_operations;
#[cfg(feature = "project")]
pub mod auto_crop;
#[cfg(feature = "gpu")]
pub mod background;
#[cfg(feature = "gpu")]
pub mod cancellation;
pub mod color;
pub mod coverage;
pub mod crop;
#[cfg(all(test, feature = "raw", feature = "gpu"))]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[cfg(all(test, feature = "raw", feature = "gpu", feature = "dng-sdk"))]
#[path = "../../../tests/support/dng_opcodes.rs"]
mod dng_opcodes;
#[cfg(all(feature = "raw", feature = "project"))]
pub use antitone_capture::embedded_preview;
#[cfg(feature = "gpu")]
pub use antitone_evaluation::evaluation;
#[cfg(any(feature = "project", feature = "gpu"))]
pub mod colour_treatments;
#[cfg(feature = "gpu")]
mod evaluation_errors;
#[cfg(all(test, feature = "gpu"))]
#[path = "../../../tests/support/evaluation_gpu.rs"]
mod evaluation_gpu;
#[cfg(feature = "export")]
pub mod export;
#[cfg(feature = "export")]
mod export_timing;
pub mod exposure_reference;
pub mod flat_field;
mod float_hash;
pub mod frame_raster;
pub mod gaussian;
pub mod geometry;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(all(feature = "gpu", feature = "export", feature = "raw"))]
pub mod gpu_export;
pub mod grade;
#[cfg(feature = "project")]
pub mod image_recipe;
pub mod lens;
#[cfg(feature = "logging")]
pub mod logging;
#[cfg(all(test, feature = "gpu"))]
#[path = "../../../tests/support/numeric_key.rs"]
mod numeric_fixture;
#[cfg(all(feature = "project", feature = "gpu", feature = "raw"))]
pub mod photo_acquisition;
#[cfg(feature = "photo-inference")]
pub mod photo_inference;
pub mod photographic;
#[cfg(all(test, feature = "project"))]
#[path = "../../../tests/support/recipe.rs"]
mod recipe_fixture;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[path = "../../../tests/support/streamed_values.rs"]
mod streamed_values;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[path = "../../../tests/support/value_plate.rs"]
mod value_plate;
// Preserve the original public paths for the film-texture models.
pub use photographic::stages::{grain, halation, image_mtf};
pub mod processing;
pub mod processing_support;
#[cfg(feature = "render")]
pub mod profiles;
#[cfg(feature = "project")]
pub mod project;
#[cfg(feature = "raw")]
pub mod raw;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod refinement;
#[cfg(feature = "render")]
pub mod rendering;
pub mod repair;
#[cfg(all(feature = "raw", feature = "gpu", any(test, feature = "test-fixtures")))]
pub mod repair_source;
#[cfg(any(
    test,
    all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    )
))]
pub mod roll_analysis;
pub mod sampling;
#[cfg(feature = "raw")]
pub mod scan;
#[cfg(feature = "project")]
pub mod scan_regions;

pub mod capture;
#[cfg(all(feature = "raw", feature = "gpu"))]
pub mod source_measurements;
pub mod source_recipe;

#[cfg(feature = "project")]
pub mod spatial_metadata;
#[cfg(any(
    feature = "raw",
    feature = "project",
    feature = "export",
    feature = "gpu"
))]
pub mod sys;
#[cfg(all(test, feature = "gpu", feature = "raw", feature = "render"))]
#[path = "../../../tests/support/working_precision.rs"]
mod working_precision;

#[cfg(all(
    feature = "gpu",
    feature = "render",
    feature = "raw",
    feature = "project"
))]
pub mod gpu_scopes;
#[cfg(feature = "gpu")]
mod reconstruction;
#[cfg(all(test, feature = "gpu", feature = "render"))]
#[path = "../../../tests/support/render_fixture.rs"]
mod render_fixture;
#[cfg(feature = "render")]
pub mod scopes;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render",
    target_os = "macos"
))]
#[path = "../../../tests/support/cache_observation/mod.rs"]
pub(crate) mod cache_observation;
#[cfg(all(
    test,
    feature = "raw",
    feature = "gpu",
    feature = "project",
    feature = "ocio-reference"
))]
#[path = "../../../tests/support/exposure_fixture.rs"]
mod exposure_fixture;
#[cfg(all(test, feature = "raw", feature = "gpu"))]
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(all(
    test,
    feature = "raw",
    feature = "gpu",
    feature = "project",
    feature = "ocio-reference"
))]
#[path = "../../../tests/support/preview_fixture.rs"]
mod preview_fixture;
#[cfg(all(test, feature = "raw", feature = "gpu"))]
#[path = "../../../tests/support/raw_fixture.rs"]
mod raw_fixture;
#[cfg(all(test, feature = "raw", feature = "gpu"))]
mod raw_test_support;

#[cfg(all(test, feature = "ocio-reference", target_os = "macos"))]
mod view_sampling_tests;

#[cfg(all(test, feature = "gpu"))]
mod shader_validation_tests;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    InvalidParameter(&'static str),
    /// A valid calculation description needs a smaller execution unit or more resources.
    EvaluationLimit(&'static str),
    InvalidCalibration {
        channel: usize,
        reason: &'static str,
    },
    NonFinitePixel {
        channel: usize,
    },
    UnusableSample(&'static str),
    NumericalOverflow,
    Raw(String),
    Gpu(String),
    GpuOutOfMemory(String),
    #[cfg(feature = "gpu")]
    EvaluationDependency(evaluation::DependencyFailure),
    Rendering(String),
    Export(String),
    DestinationExists,
    Cancelled,
    Project(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidParameter(reason) => write!(f, "Invalid parameter: {reason}"),
            Self::EvaluationLimit(reason) => write!(f, "Evaluation limit: {reason}"),
            Self::InvalidCalibration { channel, reason } => {
                write!(f, "Invalid calibration in channel {channel}: {reason}")
            }
            Self::NonFinitePixel { channel } => write!(f, "Non-finite pixel in channel {channel}"),
            Self::UnusableSample(reason) => write!(f, "Sample ignored: {reason}"),
            Self::NumericalOverflow => write!(f, "Processing exceeded the finite numeric range"),
            Self::Raw(message) => write!(f, "RAW development: {message}"),
            Self::Gpu(message) => write!(f, "GPU processing: {message}"),
            Self::GpuOutOfMemory(message) => write!(f, "Not enough graphics memory: {message}"),
            #[cfg(feature = "gpu")]
            Self::EvaluationDependency(failure) => std::fmt::Display::fmt(failure.cause(), f),
            Self::Rendering(message) => write!(f, "Output rendering: {message}"),
            Self::Export(message) => write!(f, "Export: {message}"),
            Self::DestinationExists => write!(f, "Export destination already exists"),
            Self::Cancelled => write!(f, "Operation cancelled"),
            Self::Project(message) => write!(f, "Project: {message}"),
        }
    }
}

impl From<antitone_raw::Error> for Error {
    fn from(error: antitone_raw::Error) -> Self {
        match error {
            antitone_raw::Error::Raw(message) => Self::Raw(message),
            antitone_raw::Error::InvalidParameter(message) => Self::InvalidParameter(message),
            antitone_raw::Error::NumericalOverflow => Self::NumericalOverflow,
        }
    }
}

impl From<antitone_capture::Error> for Error {
    fn from(error: antitone_capture::Error) -> Self {
        match error {
            antitone_capture::Error::InvalidParameter(message) => Self::InvalidParameter(message),
            antitone_capture::Error::NumericalOverflow => Self::NumericalOverflow,
            antitone_capture::Error::Raw(message) => Self::Raw(message),
            antitone_capture::Error::Unavailable(message) => Self::UnusableSample(message),
            antitone_capture::Error::Acquisition(message) => Self::Project(message),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            #[cfg(feature = "gpu")]
            Self::EvaluationDependency(failure) => Some(failure.cause()),
            _ => None,
        }
    }
}

#[cfg(feature = "gpu")]
impl From<antitone_gpu::allocation::Error> for Error {
    fn from(error: antitone_gpu::allocation::Error) -> Self {
        match error {
            antitone_gpu::allocation::Error::OutOfMemory(details) => Self::GpuOutOfMemory(details),
            antitone_gpu::allocation::Error::Failed(details) => Self::Gpu(details),
        }
    }
}
