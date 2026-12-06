//! Connect captured photographic inputs to physical source acquisition.
use crate::{project::Source, source::Development};

/// A photo record paired with the development used by a consumer.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSource {
    pub source: Source,
    pub development: Development,
}

#[cfg(all(feature = "gpu", feature = "raw"))]
mod initialization;
#[cfg(all(feature = "gpu", feature = "raw"))]
mod input;
#[cfg(all(feature = "gpu", feature = "raw"))]
mod registration;

#[cfg(all(feature = "gpu", feature = "raw"))]
pub use initialization::Initialization;
#[cfg(all(test, feature = "gpu", feature = "raw"))]
pub(crate) use input::load_photo;
#[cfg(all(feature = "gpu", feature = "raw"))]
pub use input::{Acquired, CameraSamples, CapturedInput};
#[cfg(all(test, feature = "gpu", feature = "raw"))]
pub(crate) use registration::developed_record;
#[cfg(all(feature = "gpu", feature = "raw"))]
pub use registration::open_source;
