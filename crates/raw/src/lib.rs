//! Native RAW development and embedded optical reconstruction.

#[cfg(feature = "native")]
use antitone_native_logging as _;

#[cfg(feature = "dng-sdk")]
pub use antitone_dng_sdk as dng;

/// Increment when RAW development changes camera samples or their framing.
pub const DEVELOPMENT_REVISION: u32 = 8;

pub mod lens;
mod region;
pub use region::Rect;

#[cfg(feature = "native")]
mod raw;
#[cfg(all(feature = "native", feature = "gpu"))]
pub use raw::demosaic;
#[cfg(feature = "native")]
pub use raw::{
    CameraBasis, DemosaicBackend, Developed, DevelopmentPriority, EmbeddedThumbnail, FrozenRaw,
    Metadata, NativeMetadata, RawFile, SonyLensData, SonyLensDataStatus, ThumbnailFormat,
    read_capture_time, version,
};

#[derive(Clone, Debug)]
pub enum Error {
    Raw(String),
    InvalidParameter(&'static str),
    NumericalOverflow,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Raw(message) => write!(f, "RAW development: {message}"),
            Self::InvalidParameter(message) => write!(f, "Invalid parameter: {message}"),
            Self::NumericalOverflow => f.write_str("Numerical overflow"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/panasonic_fixture.rs"]
mod panasonic_fixture;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/raw_fixture.rs"]
mod raw_fixture;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/sony_fixture.rs"]
mod sony_fixture;
