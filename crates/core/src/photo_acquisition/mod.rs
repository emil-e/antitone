//! Bind immutable capture facts and prepare registration-specific photographic inputs.
use crate::{
    Error,
    capture::{CaptureKey, InspectionRequest},
};
use std::path::Path;

mod facts;
mod native;
mod proxy;
mod starting_exposure;

pub use facts::PhotoFacts;
pub use native::NativePhoto;
pub use proxy::ProxyRequest;
#[cfg(feature = "render")]
pub(crate) use proxy::sample_proxy;
#[cfg(all(test, feature = "render"))]
pub(crate) use starting_exposure::digital_reference;
pub use starting_exposure::measure_digital;

/// Photographic acquisition over the caller's capture provider.
#[derive(Clone)]
pub struct Photos {
    pub captures: std::sync::Arc<dyn crate::capture::CaptureProvider>,
}

impl Photos {
    /// Resolve a missing binding once. Each caller keeps its own locator for loading.
    pub async fn capture_key(
        &self,
        locator: &Path,
        facts: &PhotoFacts,
    ) -> Result<CaptureKey, Error> {
        if facts.info().is_err() {
            self.inspect(locator, facts).await?;
        }
        facts.known_key(locator)
    }

    pub async fn inspect(&self, locator: &Path, facts: &PhotoFacts) -> Result<(), Error> {
        let header = self
            .captures
            .inspect(InspectionRequest::new(
                locator.to_owned(),
                facts.file.clone(),
            ))
            .await?;
        facts.bind_inspection(&header)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CaptureLoader, FileKey};

    #[test]
    fn one_inspection_supplies_both_interpretations_and_keeps_each_locator() {
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let facts = PhotoFacts::new(FileKey::new(raw.path()), None);
        let photos = Photos {
            captures: CaptureLoader::new().provider(None),
        };
        let first = Path::new("first.dng");
        let second = Path::new("second.dng");
        assert!(facts.known_key(first).is_err());
        let cold = pollster::block_on(photos.capture_key(first, &facts)).unwrap();
        assert_eq!(cold.path(), first);
        assert_eq!(cold.file(), &facts.file);
        assert!(facts.initial_orientation().is_some());
        assert_ne!(
            cold.info().transforms.as_shot,
            Some(cold.info().transforms.unity)
        );
        drop(raw);
        assert!(!facts.file.path().exists());
        let warm = pollster::block_on(photos.capture_key(second, &facts)).unwrap();
        assert_eq!(warm.path(), second);
        assert_eq!(cold, warm);
        let mut shifted = cold.info().clone();
        shifted.area[0] += 1;
        assert!(facts.bind(shifted).is_err());
        assert_eq!(facts.info().unwrap(), cold.info());
        assert!(facts.reference.get().is_none());
    }
}
