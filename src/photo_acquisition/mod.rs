//! Connect captured photographic inputs to physical source acquisition.
use crate::{
    processing::InputInterpretation,
    project::Source,
    source::{Development, DevelopmentRequest, DevelopmentWhiteBalance},
};

/// Negative inversion consumes unbalanced camera light; Digital starts from as-shot WB.
pub fn development_request(input: impl Into<InputInterpretation>) -> DevelopmentRequest {
    let mode = if input.into().is_negative() {
        DevelopmentWhiteBalance::Unity
    } else {
        DevelopmentWhiteBalance::AsShot
    };
    DevelopmentRequest::new(mode)
}

/// Validate supplied pixels at the photographic boundary, not in the decoder.
#[cfg(feature = "raw")]
pub(crate) fn require_compatible_white_balance(
    input: InputInterpretation,
    applied: [f64; 4],
) -> Result<(), crate::Error> {
    if development_request(input)
        .white_balance()
        .is_some_and(|required| applied != required)
    {
        return Err(crate::Error::Raw(
            "source white balance differs from input interpretation".into(),
        ));
    }
    Ok(())
}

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
