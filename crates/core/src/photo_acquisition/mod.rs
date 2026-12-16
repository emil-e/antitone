//! Resolve the RAW development and starting exposure for a photograph.
use crate::{
    processing::InputInterpretation,
    source::{DevelopmentRequest, DevelopmentWhiteBalance},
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
    request: DevelopmentRequest,
    applied: [f64; 4],
) -> Result<(), crate::Error> {
    if request
        .white_balance()
        .is_some_and(|required| applied != required)
    {
        return Err(crate::Error::Raw(
            "source white balance differs from input interpretation".into(),
        ));
    }
    Ok(())
}

#[cfg(all(feature = "gpu", feature = "raw"))]
mod facts;
#[cfg(all(feature = "gpu", feature = "raw"))]
mod input;

#[cfg(all(feature = "gpu", feature = "raw"))]
pub use facts::PhotoFacts;
#[cfg(all(feature = "gpu", feature = "raw"))]
pub use input::NativePhoto;

/// Photographic acquisition over the caller's physical source and retention policy.
#[cfg(all(feature = "gpu", feature = "raw"))]
#[derive(Clone)]
pub struct Photos {
    pub sources: std::sync::Arc<dyn crate::source::SourceProvider>,
}
