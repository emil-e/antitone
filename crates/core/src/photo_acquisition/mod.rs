//! Resolve the RAW development and starting exposure for a photograph.
#[cfg(all(feature = "gpu", feature = "raw"))]
use crate::{
    Error,
    source::{InspectionRequest, SourceKey},
};
use crate::{
    processing::InputInterpretation,
    source::{DevelopmentRequest, DevelopmentWhiteBalance},
};
#[cfg(all(feature = "gpu", feature = "raw"))]
use std::path::Path;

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
mod native;
#[cfg(all(feature = "gpu", feature = "raw"))]
mod proxy;
#[cfg(all(feature = "raw", any(feature = "gpu", test)))]
mod starting_exposure;

#[cfg(all(feature = "gpu", feature = "raw"))]
pub use facts::PhotoFacts;
#[cfg(all(feature = "gpu", feature = "raw"))]
pub use native::NativePhoto;
#[cfg(all(feature = "gpu", feature = "raw"))]
pub use proxy::ProxyRequest;
#[cfg(all(
    test,
    feature = "raw",
    any(all(feature = "gpu", feature = "render"), feature = "ocio-reference")
))]
pub(crate) use starting_exposure::digital_reference;

/// Photographic acquisition over the caller's physical source and retention policy.
#[cfg(all(feature = "gpu", feature = "raw"))]
#[derive(Clone)]
pub struct Photos {
    pub sources: std::sync::Arc<dyn crate::source::SourceProvider>,
}

#[cfg(all(feature = "gpu", feature = "raw"))]
impl Photos {
    /// Resolve a missing binding once. Each caller keeps its own locator for pixel loading.
    pub async fn source_key(
        &self,
        locator: &Path,
        facts: &PhotoFacts,
        mode: DevelopmentWhiteBalance,
    ) -> Result<SourceKey, Error> {
        if facts.development(mode).is_err() {
            self.inspect(locator, facts, mode).await?;
        }
        facts.known_key(locator, mode)
    }

    /// Camera viewing can require a header even when the photographic basis is known.
    pub async fn inspect(
        &self,
        locator: &Path,
        facts: &PhotoFacts,
        mode: DevelopmentWhiteBalance,
    ) -> Result<(), Error> {
        let request = DevelopmentRequest::new(mode).with_white_balance(
            facts
                .development(mode)
                .ok()
                .map(|value| value.white_balance),
        );
        let header = self
            .sources
            .inspect(InspectionRequest::new(
                locator.to_owned(),
                facts.file.clone(),
                request,
            ))
            .await?;
        facts.bind_inspection(mode, &header)
    }
}

#[cfg(all(test, feature = "raw", feature = "gpu"))]
mod tests {
    use super::*;
    use crate::source::DevelopmentWhiteBalance::{AsShot, Unity};
    use crate::source::FileKey;

    #[test]
    fn cold_and_warm_keys_keep_each_locator_without_reinspecting_a_bound_file() {
        let raw = crate::raw::fixture::bayer_dng();
        let facts = PhotoFacts::new(FileKey::new(raw.path()), None);
        let photos = Photos {
            sources: crate::source::SourceLoader::new().provider(None),
        };
        let first = Path::new("first.dng");
        let second = Path::new("second.dng");
        assert!(facts.known_key(first, Unity).is_err());
        let cold = pollster::block_on(photos.source_key(first, &facts, Unity)).unwrap();
        assert_eq!(cold.path(), first);
        assert_eq!(cold.file(), &facts.file);
        drop(raw);
        assert!(!facts.file.path().exists());
        let warm = pollster::block_on(photos.source_key(second, &facts, Unity)).unwrap();
        assert_eq!(warm.path(), second);
        assert_eq!(cold, warm);
        assert!(pollster::block_on(photos.source_key(second, &facts, AsShot)).is_err());
        assert!(facts.development(AsShot).is_err());
        assert!(facts.reference.get().is_none());
    }

    #[test]
    fn both_developments_keep_the_first_orientation_and_reject_a_changed_binding() {
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let facts = PhotoFacts::new(FileKey::new(raw.path()), None);
        let photos = Photos {
            sources: crate::source::SourceLoader::new().provider(None),
        };
        let as_shot = pollster::block_on(photos.source_key(raw.path(), &facts, AsShot)).unwrap();
        assert_eq!(as_shot.development().white_balance, [2., 1., 3., 1.]);
        let first = facts.initial_orientation().unwrap();
        assert!(facts.development(Unity).is_err());
        let unity = pollster::block_on(photos.source_key(raw.path(), &facts, Unity)).unwrap();
        assert_eq!(unity.development().white_balance, crate::source::UNITY_WB);
        assert_eq!(facts.initial_orientation(), Some(first));
        let mut shifted = as_shot.development().clone();
        shifted.layout.dimensions[0] += 4;
        shifted.layout.active_area[0] += 1;
        assert!(facts.bind(shifted).is_err());
        assert_eq!(facts.development(AsShot).unwrap(), as_shot.development());
    }
}
