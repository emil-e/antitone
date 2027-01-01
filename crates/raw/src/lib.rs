//! Immutable camera measurements, metadata and embedded lens profiles.

#[cfg(feature = "native")]
use antitone_native_logging as _;

#[cfg(feature = "dng-sdk")]
pub use antitone_dng_sdk as dng;

pub mod acquisition;
pub mod lens;
mod region;
pub use region::Rect;

#[cfg(feature = "native")]
mod raw;
#[cfg(feature = "native")]
pub use raw::{EmbeddedThumbnail, ThumbnailFormat, capture, read_capture_time, version};

#[derive(Clone, Debug)]
pub enum Error {
    Raw(String),
    InvalidParameter(&'static str),
    NumericalOverflow,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Raw(message) => write!(f, "RAW capture: {message}"),
            Self::InvalidParameter(message) => write!(f, "Invalid parameter: {message}"),
            Self::NumericalOverflow => f.write_str("Numerical overflow"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(all(test, feature = "native", feature = "dng-sdk"))]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/panasonic_fixture.rs"]
mod panasonic_fixture;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/sony_fixture.rs"]
mod sony_fixture;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/sony_ycc_fixture.rs"]
mod sony_ycc_fixture;
