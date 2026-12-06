//! Captured physical inputs. Callers request a source or proxy; resolution and storage stay here.
use super::{FileKey, Priority, SourceKey, SourceProvider};
use crate::{
    Error,
    development_metadata::Capture,
    exposure_reference::ReferenceExposure,
    photo_preparation::PreparedSource,
    processing::InputInterpretation,
    project::Source,
    scan::CameraPixels,
    source::{DevelopmentWhiteBalance, ResolvedSource},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug)]
enum Definition {
    Photo(Arc<Photograph>),
    Reference {
        white_balance: Option<[f64; 4]>,
        header: Arc<OnceLock<(ResolvedSource, FileKey)>>,
        reference: Arc<OnceLock<ReferenceExposure>>,
    },
}

#[derive(Debug)]
pub(crate) struct Photograph {
    pub record: Source,
    pub development: Capture,
}

#[derive(Clone, Debug)]
pub struct Input {
    path: PathBuf,
    file: FileKey,
    input: InputInterpretation,
    definition: Definition,
}

pub struct Acquired {
    pub(crate) prepared: PreparedSource,
    pub(crate) record: ResolvedSource,
    pub(crate) file: FileKey,
    #[cfg(all(test, feature = "gpu", feature = "raw", feature = "project"))]
    capture_observer: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// Original camera sites and the development that supplied them; no full-image lease is retained.
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
#[derive(Clone)]
pub struct CameraSamples {
    key: SourceKey,
    development: crate::source::Development,
    pixels: Arc<crate::scan::AnalysisInput>,
}

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
impl CameraSamples {
    pub fn key(&self) -> &SourceKey {
        &self.key
    }
    pub fn development(&self) -> &crate::source::Development {
        &self.development
    }
    pub fn pixels(&self) -> Arc<crate::scan::AnalysisInput> {
        self.pixels.clone()
    }
    pub fn file(&self) -> &FileKey {
        self.key.file()
    }
}

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
impl Acquired {
    pub fn developed(&self) -> &Arc<crate::scan::DevelopedSource> {
        &self.prepared.source
    }

    pub fn into_parts(self) -> (PreparedSource, ResolvedSource, FileKey) {
        (self.prepared, self.record, self.file)
    }

    pub async fn camera_samples(
        self,
        cancelled: &crate::cancellation::Cancellation,
    ) -> Result<Option<CameraSamples>, Error> {
        let key = SourceKey::for_load(&self.file.path, self.file.clone(), &self.record.development);
        let development = self.record.development;
        let source = self.prepared.source;
        let stopped = cancelled.clone();
        #[cfg(test)]
        let observer = self.capture_observer;
        let pixels = crate::background::compute(cancelled, move || {
            #[cfg(test)]
            if let Some(observer) = observer {
                observer();
            }
            crate::scan::AnalysisInput::capture(&source, || stopped.is_cancelled())
                .map(|pixels| pixels.map(Arc::new))
        })
        .await?
        .flatten();
        Ok(pixels.map(|pixels| CameraSamples {
            key,
            development,
            pixels,
        }))
    }
}

impl Input {
    pub fn photo(
        path: PathBuf,
        file: FileKey,
        input: impl Into<InputInterpretation>,
        record: Source,
        development: Capture,
    ) -> Self {
        Self {
            path,
            file,
            input: input.into(),
            definition: Definition::Photo(Arc::new(Photograph {
                record,
                development,
            })),
        }
    }

    pub fn reference(
        path: PathBuf,
        file: FileKey,
        white_balance: Option<[f64; 4]>,
        input: impl Into<InputInterpretation>,
        reference: Arc<OnceLock<ReferenceExposure>>,
    ) -> Self {
        Self {
            path,
            file,
            input: input.into(),
            definition: Definition::Reference {
                white_balance,
                header: Arc::default(),
                reference,
            },
        }
    }

    pub fn same_request(&self, other: &Self) -> bool {
        self.path == other.path
            && self.file == other.file
            && DevelopmentWhiteBalance::for_input(self.input)
                == DevelopmentWhiteBalance::for_input(other.input)
            && match (&self.definition, &other.definition) {
                (Definition::Photo(a), Definition::Photo(b)) => a.development == b.development,
                (
                    Definition::Reference {
                        white_balance: a, ..
                    },
                    Definition::Reference {
                        white_balance: b, ..
                    },
                ) => a == b,
                _ => false,
            }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn reference_exposure(&self) -> Arc<OnceLock<ReferenceExposure>> {
        match &self.definition {
            Definition::Photo(photo) => photo.development.reference_slot(),
            Definition::Reference { reference, .. } => reference.clone(),
        }
    }

    pub fn development(&self) -> Option<Capture> {
        match &self.definition {
            Definition::Photo(photo) => Some(photo.development.clone()),
            Definition::Reference { .. } => None,
        }
    }

    pub fn record(&self) -> Result<ResolvedSource, Error> {
        match &self.definition {
            Definition::Photo(photo) => {
                let development = photo.development.resolved()?.clone();
                let mut source = photo.record.clone();
                if let Some(initial) = photo.development.initial_photo() {
                    initial.initialize_orientation(&mut source);
                }
                Ok(ResolvedSource {
                    source,
                    development,
                })
            }
            Definition::Reference { header, .. } => header
                .get()
                .map(|(record, _)| record.clone())
                .ok_or(Error::UnusableSample("source has not been acquired")),
        }
    }

    pub fn cached_key(&self) -> Option<SourceKey> {
        let record = self.record().ok()?;
        let file = match &self.definition {
            Definition::Photo(_) => &self.file,
            Definition::Reference { header, .. } => &header.get()?.1,
        };
        Some(SourceKey::for_load(
            &self.path,
            file.clone(),
            &record.development,
        ))
    }

    async fn key(&self) -> Result<SourceKey, Error> {
        match &self.definition {
            Definition::Photo(photo) => {
                let development = photo.development.acquire().await?;
                photo.development.orientation(&photo.record)?;
                Ok(SourceKey::for_load(
                    &self.path,
                    self.file.clone(),
                    &development,
                ))
            }
            Definition::Reference {
                white_balance,
                header,
                ..
            } => {
                if header.get().is_none() {
                    let path = self.path.clone();
                    let white_balance = *white_balance;
                    let mode = DevelopmentWhiteBalance::for_input(self.input);
                    let (record, file) = crate::background::run(move |_| {
                        let (record, raw) =
                            super::metadata::open_source_with_wb(&path, mode, white_balance)?;
                        Ok::<_, Error>((record, raw.file.clone()))
                    })
                    .await
                    .map_err(|_| Error::UnusableSample("source header worker panicked"))??;
                    let _ = header.set((record, file));
                }
                let (record, file) = header.get().expect("resolved reference header");
                Ok(SourceKey::for_load(
                    &self.path,
                    file.clone(),
                    &record.development,
                ))
            }
        }
    }

    pub async fn source(
        &self,
        provider: &dyn SourceProvider,
        priority: Priority,
    ) -> Result<Acquired, Error> {
        let key = self
            .key()
            .await
            .map_err(|error| Error::Raw(format!("{}: {error}", self.path.display())))?;
        let file = key.file().clone();
        let prepared = crate::photo_preparation::acquire(
            provider,
            key,
            priority,
            self.input,
            self.reference_exposure(),
        )
        .await?;
        let record = self.record()?;
        let developed = &prepared.source;
        record.development.require_decoded(developed)?;
        if let Definition::Photo(photo) = &self.definition {
            photo.development.observe_preview(
                developed
                    .metadata()
                    .source_preview(developed.white_balance()),
            );
        }
        Ok(Acquired {
            prepared,
            record,
            file,
            #[cfg(all(test, feature = "gpu", feature = "raw", feature = "project"))]
            capture_observer: provider.camera_capture_observer(),
        })
    }

    #[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
    pub async fn camera_samples(
        &self,
        provider: &dyn SourceProvider,
        cached: Option<(SourceKey, Arc<crate::scan::AnalysisInput>)>,
        cancelled: &crate::cancellation::Cancellation,
    ) -> Result<Option<CameraSamples>, Error> {
        if cancelled.is_cancelled() {
            return Ok(None);
        }
        let key = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                self.key()
                    .await
                    .map(Some)
                    .map_err(|error| Error::Raw(format!("{}: {error}", self.path.display())))
            },
        )
        .await?;
        let Some(key) = key else {
            return Ok(None);
        };
        if let Some((stored, pixels)) = cached
            && stored == key
        {
            let development = self.record()?.development;
            if pixels.area() != development.layout.active_area.into() {
                return Err(Error::InvalidParameter(
                    "captured camera grid differs from source",
                ));
            }
            return Ok((!cancelled.is_cancelled()).then_some(CameraSamples {
                key,
                development,
                pixels,
            }));
        }
        let acquired = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async { self.source(provider, Priority::Foreground).await.map(Some) },
        )
        .await?;
        let Some(acquired) = acquired else {
            return Ok(None);
        };
        acquired.camera_samples(cancelled).await
    }

    pub async fn proxy(
        &self,
        provider: &dyn SourceProvider,
        priority: Priority,
    ) -> Result<Arc<CameraPixels>, Error> {
        let key = self.key().await?;
        let proxy = provider.load_proxy(key, priority).await?;
        if let Definition::Photo(photo) = &self.definition {
            photo.development.acquire_preview().await?;
        }
        Ok(proxy)
    }

    #[cfg(feature = "render")]
    pub async fn metered_proxy(
        &self,
        recipe: &crate::image_recipe::SourceRecipe,
        provider: &dyn SourceProvider,
        priority: Priority,
        cached: Option<Arc<CameraPixels>>,
    ) -> Result<Arc<CameraPixels>, Error> {
        let key = self.key().await?;
        let captured = &recipe.source_development;
        if !captured.matches_file(key.file.path()) || captured.resolved()? != key.development() {
            return Err(Error::Raw(
                "proxy request differs from the photographic recipe".into(),
            ));
        }
        let pixels = match cached {
            Some(pixels) => pixels,
            None => provider.load_proxy(key.clone(), priority).await?,
        };
        let identity = crate::acquisition::camera::identity::Identity::proxy(&pixels);
        if !key.matches_proxy(&pixels)
            || identity.file().is_some_and(|file| file != key.file.path())
            || !identity.matches_development(key.development())
        {
            return Err(Error::Raw("proxy differs from requested source".into()));
        }
        if recipe.input.is_negative() || recipe.starting_exposure().is_some() {
            return Ok(pixels);
        }
        let preview = provider.load_preview(key).await;
        let input = recipe.input;
        let reference = captured.reference_slot();
        crate::background::run(move |_| {
            crate::photo_preparation::meter_proxy(&reference, input, &pixels, preview);
            pixels
        })
        .await
        .map_err(|_| Error::UnusableSample("proxy preparation worker panicked"))
    }

    pub async fn preview(&self, provider: &dyn SourceProvider) -> super::PreviewResult {
        let key = self.key().await.map_err(|error| error.to_string())?;
        provider.load_preview(key).await
    }

    pub fn matches(&self, path: &Path, file: &FileKey, record: &ResolvedSource) -> bool {
        self.path == path
            && self
                .record()
                .is_ok_and(|expected| expected.development == record.development)
            && match &self.definition {
                Definition::Photo(_) => &self.file == file,
                Definition::Reference { header, .. } => {
                    header.get().is_some_and(|(_, expected)| expected == file)
                }
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        processing::InputSettings,
        source::{SourceFuture, SourceLoader},
    };
    use futures_lite::future::{block_on, poll_once};
    use std::{
        sync::{Mutex, mpsc},
        time::Duration,
    };

    #[test]
    fn cancelling_actual_camera_capture_waits_for_the_running_worker_and_yields_no_samples() {
        struct ObservedCapture {
            backend: SourceLoader,
            observe: Arc<dyn Fn() + Send + Sync>,
        }

        impl SourceProvider for ObservedCapture {
            fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_> {
                self.backend.load_source(key, priority)
            }

            fn camera_capture_observer(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
                Some(self.observe.clone())
            }
        }

        let file = crate::raw::fixture::bayer_dng();
        let input = Input::reference(
            file.path().to_owned(),
            FileKey::new(file.path()),
            Some([1.; 4]),
            InputSettings::default(),
            Arc::default(),
        );
        let (entered, started) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let resume = Mutex::new(resume);
        let provider = ObservedCapture {
            backend: SourceLoader::new(),
            observe: Arc::new(move || {
                entered.send(()).unwrap();
                resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }),
        };
        let acquired = block_on(input.source(&provider, Priority::Foreground)).unwrap();
        let original = Arc::downgrade(acquired.developed());
        let cancelled = crate::cancellation::Cancellation::default();
        let mut capture = std::pin::pin!(acquired.camera_samples(&cancelled));
        assert!(block_on(poll_once(&mut capture)).is_none());
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        cancelled.cancel();
        assert!(block_on(poll_once(&mut capture)).is_none());
        assert!(
            original.upgrade().is_some(),
            "the actual capture still owns its source"
        );

        release.send(()).unwrap();
        assert!(block_on(capture).unwrap().is_none());
        assert!(original.upgrade().is_none());
        provider.backend.close_and_wait().unwrap();
    }
}
