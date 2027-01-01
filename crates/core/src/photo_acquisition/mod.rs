//! Bind immutable capture facts and prepare registration-specific photographic inputs.
use crate::{
    Error,
    capture::InspectionRequest,
    source_recipe::{Inputs, SourceKey},
};
use std::path::Path;

mod facts;
mod native;
pub(crate) mod proxy;
mod starting_exposure;

pub use facts::PhotoFacts;
pub use native::NativePhoto;
pub use proxy::{ProxyRequest, ProxySamples};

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
    pub async fn source_key(&self, locator: &Path, facts: &PhotoFacts) -> Result<SourceKey, Error> {
        if facts.info().is_err() {
            self.inspect(locator, facts).await?;
        }
        facts.known_key(locator)
    }

    pub async fn inspect(&self, locator: &Path, facts: &PhotoFacts) -> Result<(), Error> {
        let headers = facts
            .files()
            .acquire(|file| async move {
                let path = match facts.files() {
                    Inputs::Capture(_) => locator,
                    Inputs::Rgb(_) => file.path(),
                };
                self.captures
                    .inspect(InspectionRequest::new(path.to_owned(), file.clone()))
                    .await
                    .map_err(|error| facts.files().at_input(path, error))
            })
            .await?;
        let orientation = headers
            .first()
            .capture_flip
            .as_ref()
            .ok()
            .copied()
            .and_then(|flip| crate::raw::photo_orientation_from_libraw_flip(flip).ok());
        let key = SourceKey::new(headers.map(|header| header.key().clone()))?;
        facts.bind_inspection(key, orientation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CaptureLoader, FileKey};

    #[test]
    fn rgb_inspection_publishes_all_headers_together_and_can_retry_a_missing_input() {
        let raw = crate::raw::fixture::bayer_dng();
        let dir = tempfile::tempdir().unwrap();
        let last = dir.path().join("blue.dng");
        let files = [raw.path(), raw.path(), last.as_path()]
            .map(|path| Inputs::Capture(FileKey::new(path)));
        let facts = PhotoFacts::from_files(Inputs::Rgb(Box::new(files)), None);
        let photos = Photos {
            captures: CaptureLoader::new().provider(None),
        };
        let resolve = || pollster::block_on(photos.source_key(raw.path(), &facts));
        assert!(resolve().unwrap_err().to_string().contains("blue.dng"));
        assert!(facts.info().is_err());
        assert!(facts.initial_orientation().is_none());
        std::fs::copy(raw.path(), &last).unwrap();
        let key = resolve().unwrap();
        assert!(facts.matches_key(&key));
        assert_eq!(key.inputs().leaves().last().unwrap().path(), last);
    }

    #[test]
    fn retiring_a_partial_rgb_load_releases_the_completed_input() {
        use crate::capture::{CaptureFuture, CaptureKey, CaptureProvider, LoadedCapture, Priority};
        use std::{
            sync::Arc,
            task::{Context, Poll, Waker},
        };
        struct PendingGreen(Arc<LoadedCapture>);
        impl CaptureProvider for PendingGreen {
            fn load_capture(&self, key: CaptureKey, _: Priority) -> CaptureFuture<'_> {
                if key.matches(&self.0) {
                    Box::pin(std::future::ready(Ok(self.0.clone())))
                } else {
                    Box::pin(std::future::pending())
                }
            }
        }
        let raw = crate::raw::fixture::bayer_dng();
        let provider = PendingGreen(LoadedCapture::open(raw.path()).unwrap());
        let keys = [raw.path(), Path::new("green"), Path::new("blue")]
            .map(|path| Inputs::Capture(CaptureKey::new(path, provider.0.info())));
        let key = SourceKey::new(Inputs::Rgb(Box::new(keys))).unwrap();
        let mut load = Box::pin(key.load(&provider, Priority::Foreground));
        assert!(matches!(
            load.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        ));
        assert_eq!(Arc::strong_count(&provider.0), 2);
        drop(load);
        assert_eq!(Arc::strong_count(&provider.0), 1);
    }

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
        let cold = pollster::block_on(photos.source_key(first, &facts)).unwrap();
        assert_eq!(cold.path(), first);
        assert_eq!(cold.file(), facts.files().first());
        assert!(facts.initial_orientation().is_some());
        assert_ne!(
            cold.info().transforms.as_shot,
            Some(cold.info().transforms.unity)
        );
        drop(raw);
        assert!(!facts.files().first().path().exists());
        let warm = pollster::block_on(photos.source_key(second, &facts)).unwrap();
        assert_eq!(warm.path(), second);
        assert_eq!(cold, warm);
        let mut shifted = cold.info().clone();
        shifted.area[0] += 1;
        assert!(facts.bind(shifted).is_err());
        assert_eq!(facts.info().unwrap(), cold.info());
        assert!(facts.reference.get().is_none());
    }
}
