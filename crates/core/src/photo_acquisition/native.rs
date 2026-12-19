//! Native pixels for a photograph, independent of edits and display resources.
use super::{PhotoFacts, Photos, development_request};
use crate::{
    Error,
    exposure_reference::ReferenceExposure,
    geometry::Orientation,
    processing::InputSettings,
    scan::{CameraPixels, DevelopedSource},
    source::{Priority, SourceKey},
};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone)]
pub struct NativePhoto {
    pub key: SourceKey,
    pub developed: Arc<DevelopedSource>,
    pub reference: Option<ReferenceExposure>,
}

impl NativePhoto {
    pub fn area(&self) -> crate::raw::Rect {
        self.key.development().layout.active_area.into()
    }
}

impl Photos {
    /// Capture only the photographic choices that affect acquisition.
    pub fn acquire(
        &self,
        locator: PathBuf,
        facts: Arc<PhotoFacts>,
        input: &InputSettings,
        orientation: Option<Orientation>,
    ) -> impl Future<Output = Result<(NativePhoto, Option<Arc<CameraPixels>>), Error>> + use<> {
        let photos = self.clone();
        let request = development_request(input);
        let meter = !input.is_negative();
        async move {
            let at_source = |error| Error::Raw(format!("{}: {error}", locator.display()));
            let key = photos
                .source_key(&locator, &facts, request.mode)
                .await
                .map_err(at_source)?;
            crate::project::require_orientation(orientation, facts.initial_orientation())
                .map_err(at_source)?;
            let developed = photos
                .sources
                .load_source(key.clone(), Priority::Foreground)
                .await?;
            if !key.matches(&developed) {
                return Err(Error::Project(
                    "prepared source differs from requested development".into(),
                ));
            }
            super::require_compatible_white_balance(request, developed.white_balance())?;

            let reference = if meter {
                Some(
                    photos
                        .starting_exposure(
                            &key,
                            facts,
                            Some(developed.clone()),
                            Priority::Foreground,
                        )
                        .await?,
                )
            } else {
                None
            };
            let proxy = photos.sources.available_proxy(&key);
            Ok((
                NativePhoto {
                    key,
                    developed,
                    reference,
                },
                proxy,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{Development, FileKey, SourceLoader, SourceProvider};
    use futures_lite::future::block_on;

    #[test]
    fn negative_acquisition_rejects_non_unity_pixels_even_if_the_binding_matches() {
        use crate::source::DevelopmentWhiteBalance::Unity;

        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let loader = SourceLoader::for_tests();
        let pixels = DevelopedSource::open_fixture(raw.path(), None).unwrap();
        assert_eq!(pixels.white_balance(), [2., 1., 3., 1.]);
        let facts = Arc::new(PhotoFacts::new(FileKey::new(raw.path()), None));
        facts
            .bind(Development::from_developed(&pixels, Unity).unwrap())
            .unwrap();
        let input = InputSettings::default();
        let photos = Photos {
            sources: loader.provider(None),
        };
        let result =
            block_on(photos.acquire(raw.path().into(), facts, &input, Some(Default::default())));
        assert!(matches!(result, Err(Error::Raw(message))
            if message == "source white balance differs from input interpretation"));

        let facts = Arc::new(PhotoFacts::new(FileKey::new(raw.path()), None));
        let (photo, _) =
            block_on(photos.acquire(raw.path().into(), facts.clone(), &input, None)).unwrap();
        assert_eq!(photo.developed.white_balance(), crate::source::UNITY_WB);
        assert!(facts.reference.get().is_none());
        loader.close();
    }

    #[test]
    fn cacheless_preparation_does_not_bypass_backend_development_validation() {
        use crate::scan::DevelopedSource;
        use crate::source::{DevelopmentWhiteBalance, Error as SourceError, SourceFuture};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Existing {
            source: Arc<DevelopedSource>,
            calls: AtomicUsize,
        }

        impl SourceProvider for Existing {
            fn load_source(&self, _: SourceKey, _: Priority) -> SourceFuture<'_> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                Box::pin(async { Ok::<_, SourceError>(self.source.clone()) })
            }
        }

        let file = crate::raw::fixture::bayer_dng();
        let source = DevelopedSource::open_fixture(file.path(), Some([1.; 4])).unwrap();
        let mut development =
            Development::from_developed(&source, DevelopmentWhiteBalance::AsShot).unwrap();
        development.camera_to_ap1[0][0] *= 1.01;
        let key = SourceKey::new(file.path(), &development);
        assert!(
            !key.matches(&source),
            "control must describe different source pixels"
        );

        let provider = Arc::new(Existing {
            source,
            calls: AtomicUsize::new(0),
        });
        let facts = Arc::new(PhotoFacts::new(key.file().clone(), None));
        facts.bind(development).unwrap();
        let result = block_on(
            Photos {
                sources: provider.clone(),
            }
            .acquire(
                file.path().into(),
                facts,
                &InputSettings::Digital {},
                Some(Default::default()),
            ),
        );
        assert!(matches!(result, Err(Error::Project(_))));
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    }
}
