//! Bind immutable capture facts and prepare registration-specific photographic inputs.
use crate::{Error, source_recipe::SourceKey};

mod facts;
mod originals;
pub(crate) mod proxy;
mod starting_exposure;

pub use facts::PhotoFacts;
pub use originals::Originals;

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
    pub async fn source_key(&self, facts: &PhotoFacts) -> Result<SourceKey, Error> {
        if let Ok(key) = facts.known_key() {
            return Ok(key.clone());
        }
        let headers = facts
            .files()
            .acquire(|file| async move {
                self.captures
                    .inspect(file.clone())
                    .await
                    .map_err(|error| facts.files().at_input(file.path(), error))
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
        facts.bind_inspection(key.clone(), orientation)?;
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capture::{CaptureLoader, FileKey},
        source_recipe::Inputs,
    };
    use std::path::Path;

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
        let resolve = || pollster::block_on(photos.source_key(&facts));
        assert!(resolve().unwrap_err().to_string().contains("blue.dng"));
        assert!(facts.known_key().is_err());
        assert!(facts.initial_orientation().is_none());
        std::fs::copy(raw.path(), &last).unwrap();
        let key = resolve().unwrap();
        assert!(facts.matches_key(&key));
        assert_eq!(key.inputs().leaves().last().unwrap().path(), last);
    }

    #[test]
    fn deferred_rgb_preserves_capture_order_and_only_holds_complete_inputs() {
        use crate::capture::{CaptureKey, LoadedCapture, PixelCache};
        use std::sync::Arc;

        let files = std::array::from_fn::<_, 3, _>(|_| crate::raw::fixture::bayer_dng());
        let captures = files
            .each_ref()
            .map(|file| LoadedCapture::open(file.path()).unwrap());
        let keys = captures
            .each_ref()
            .map(|capture| CaptureKey::new(capture.path(), &capture.info()));
        let source =
            SourceKey::new(Inputs::Rgb(Box::new(keys.clone().map(Inputs::Capture)))).unwrap();
        let cache = PixelCache::new(0);
        let publish = |i: usize| {
            cache
                .publish_capture(keys[i].clone(), captures[i].clone())
                .unwrap();
        };
        publish(0);
        publish(2);
        assert!(source.leased(&cache).is_none());
        assert_eq!(Arc::strong_count(&captures[0]), 1);
        publish(1);
        let leased = source.leased(&cache).unwrap();
        drop(cache);
        assert!(
            leased
                .inputs()
                .leaves()
                .zip(&captures)
                .all(|(a, b)| Arc::ptr_eq(a, b))
        );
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
            .map(|path| Inputs::Capture(CaptureKey::new(path, &provider.0.info())));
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
    fn one_inspection_supplies_both_interpretations_without_reopening() {
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let facts = PhotoFacts::new(FileKey::new(raw.path()), None);
        let photos = Photos {
            captures: CaptureLoader::new().provider(None),
        };
        assert!(facts.known_key().is_err());
        let cold = pollster::block_on(photos.source_key(&facts)).unwrap();
        assert_eq!(cold.file(), facts.files().first());
        assert!(facts.initial_orientation().is_some());
        assert_ne!(cold.transforms().as_shot, Some(cold.transforms().unity));
        drop(raw);
        assert!(!facts.files().first().path().exists());
        let warm = pollster::block_on(photos.source_key(&facts)).unwrap();
        assert_eq!(cold, warm);
        let mut shifted = cold.capture_info().unwrap().clone();
        shifted.area[0] += 1;
        assert!(facts.bind(shifted).is_err());
        assert_eq!(facts.known_key().unwrap(), &cold);
        assert!(facts.reference.get().is_none());
    }
}
