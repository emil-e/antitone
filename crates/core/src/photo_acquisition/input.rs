//! Resolve physical inputs and attach the captured photo's starting exposure.
use super::ResolvedSource;
use crate::source::{
    Development, DevelopmentRequest, FileKey, Priority, SourceFile, SourceKey, SourceProvider,
    SourceRequest,
};
use crate::{
    Error, development_metadata::Capture, exposure_reference::ReferenceExposure,
    geometry::Orientation, photo_preparation::PreparedSource, processing::InputInterpretation,
    project::Source, scan::CameraPixels,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug)]
enum Definition {
    Photo(Arc<Photograph>),
    Reference {
        development: DevelopmentRequest,
        reference: Arc<OnceLock<ReferenceExposure>>,
    },
}

#[derive(Debug)]
struct Photograph {
    pub record: Source,
    pub development: Capture,
}

#[derive(Clone, Debug)]
pub struct CapturedInput {
    file: SourceFile,
    input: InputInterpretation,
    definition: Definition,
}

pub struct Acquired {
    prepared: PreparedSource,
    record: ResolvedSource,
    key: SourceKey,
    #[cfg(test)]
    capture_observer: Option<Box<dyn FnOnce() + Send>>,
}

/// Original camera sites and the development that supplied them; no full-image lease is retained.
#[derive(Clone)]
pub struct CameraSamples {
    key: SourceKey,

    pixels: Arc<crate::scan::AnalysisInput>,
}

impl CameraSamples {
    pub fn key(&self) -> &SourceKey {
        &self.key
    }
    pub fn development(&self) -> &crate::source::Development {
        self.key.development()
    }
    pub fn pixels(&self) -> Arc<crate::scan::AnalysisInput> {
        self.pixels.clone()
    }
    pub fn file(&self) -> &FileKey {
        self.key.file()
    }
}

impl Acquired {
    pub fn developed(&self) -> &Arc<crate::scan::DevelopedSource> {
        &self.prepared.source
    }

    pub fn into_parts(self) -> (PreparedSource, ResolvedSource, FileKey) {
        (self.prepared, self.record, self.key.file().clone())
    }

    pub async fn camera_samples(
        self,
        cancelled: &crate::cancellation::Cancellation,
    ) -> Result<Option<CameraSamples>, Error> {
        let key = self.key;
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
        Ok(pixels.map(|pixels| CameraSamples { key, pixels }))
    }
}

impl CapturedInput {
    pub fn photo(
        path: PathBuf,
        file: FileKey,
        input: impl Into<InputInterpretation>,
        record: Source,
        development: Capture,
    ) -> Self {
        Self {
            file: SourceFile::new(path, file),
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
        development: DevelopmentRequest,
        input: impl Into<InputInterpretation>,
        reference: Arc<OnceLock<ReferenceExposure>>,
    ) -> Self {
        Self {
            file: SourceFile::new(path, file),
            input: input.into(),
            definition: Definition::Reference {
                development,
                reference,
            },
        }
    }

    pub fn same_request(&self, other: &Self) -> bool {
        self.file == other.file
            && self.input.is_negative() == other.input.is_negative()
            && match (&self.definition, &other.definition) {
                (Definition::Photo(a), Definition::Photo(b)) => a.development == b.development,
                (
                    Definition::Reference { development: a, .. },
                    Definition::Reference { development: b, .. },
                ) => a == b,
                _ => false,
            }
    }

    pub fn path(&self) -> &Path {
        &self.file.locator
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
            Definition::Reference { .. } => {
                Err(Error::UnusableSample("source is not a registered photo"))
            }
        }
    }

    pub fn cached_key(&self) -> Option<SourceKey> {
        match &self.definition {
            Definition::Photo(photo) => Some(SourceKey::from_file(
                self.file.clone(),
                photo.development.resolved().ok()?.clone(),
            )),
            Definition::Reference { .. } => None,
        }
    }

    pub fn known_development(&self) -> Result<&Development, Error> {
        match &self.definition {
            Definition::Photo(photo) => photo.development.resolved(),
            Definition::Reference { .. } => {
                Err(Error::UnusableSample("source is not a registered photo"))
            }
        }
    }

    async fn inspect(
        &self,
        provider: &dyn SourceProvider,
    ) -> Result<(SourceKey, Orientation), Error> {
        match &self.definition {
            Definition::Photo(photo) => {
                let development = photo.development.acquire(provider).await?;
                let orientation = photo.development.orientation(&photo.record)?;
                Ok((
                    SourceKey::from_file(self.file.clone(), development),
                    orientation,
                ))
            }
            Definition::Reference { development, .. } => {
                let request = SourceRequest::capture(self.path().to_owned(), *development).await?;
                let header = provider.inspect(request).await.map_err(|error| {
                    Error::Project(format!("{}: {error}", self.path().display()))
                })?;
                let orientation = header
                    .capture_flip
                    .clone()
                    .map_err(Error::from)
                    .and_then(crate::raw::photo_orientation_from_libraw_flip)
                    .map_err(|error| Error::Project(error.to_string()))?;
                Ok((header.into_key(), orientation))
            }
        }
    }

    /// Develop the captured RAW without metering or preparing a positive image.
    pub async fn native_source(
        &self,
        provider: &dyn SourceProvider,
        priority: Priority,
    ) -> Result<Arc<crate::scan::DevelopedSource>, Error> {
        let (key, _) = self
            .inspect(provider)
            .await
            .map_err(|error| Error::Raw(format!("{}: {error}", self.path().display())))?;
        load_native(provider, &key, priority).await
    }

    pub async fn source(
        &self,
        provider: &dyn SourceProvider,
        priority: Priority,
    ) -> Result<Acquired, Error> {
        let (key, orientation) = self
            .inspect(provider)
            .await
            .map_err(|error| Error::Raw(format!("{}: {error}", self.path().display())))?;
        self.load_source(provider, key, orientation, priority).await
    }

    async fn load_source(
        &self,
        provider: &dyn SourceProvider,
        key: SourceKey,
        orientation: Orientation,
        priority: Priority,
    ) -> Result<Acquired, Error> {
        let prepared = load_photo(
            provider,
            key.clone(),
            priority,
            self.input,
            self.reference_exposure(),
        )
        .await?;
        let mut source = match &self.definition {
            Definition::Photo(photo) => photo.record.clone(),
            Definition::Reference { .. } => Source::new(key.path().to_owned()),
        };
        source.orientation = Some(orientation);
        let record = ResolvedSource {
            source,
            development: key.development().clone(),
        };
        Ok(Acquired {
            prepared,
            record,
            key,
            #[cfg(test)]
            capture_observer: None,
        })
    }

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
                self.inspect(provider)
                    .await
                    .map(Some)
                    .map_err(|error| Error::Raw(format!("{}: {error}", self.path().display())))
            },
        )
        .await?;
        let Some((key, orientation)) = key else {
            return Ok(None);
        };
        if let Some((stored, pixels)) = cached
            && stored == key
        {
            if pixels.area() != key.development().layout.active_area.into() {
                return Err(Error::InvalidParameter(
                    "captured camera grid differs from source",
                ));
            }
            return Ok((!cancelled.is_cancelled()).then_some(CameraSamples { key, pixels }));
        }
        let acquired = futures_lite::future::or(
            async {
                cancelled.wait().await;
                Ok(None)
            },
            async {
                self.load_source(provider, key, orientation, Priority::Foreground)
                    .await
                    .map(Some)
            },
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
        let previously_bound = self.cached_key().is_some();
        let (key, _) = self.inspect(provider).await?;
        let proxy = provider.load_proxy(key.clone(), priority).await?;
        if let Definition::Photo(photo) = &self.definition
            && previously_bound
            && provider.known_viewing(&key).is_none()
        {
            photo.development.inspect(provider).await?;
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
    ) -> Result<(Arc<CameraPixels>, Option<ReferenceExposure>), Error> {
        let (key, _) = self.inspect(provider).await?;
        let captured = &recipe.binding;
        if !captured.matches_file(key.file().path()) || captured.development() != key.development()
        {
            return Err(Error::Raw(
                "proxy request differs from the photographic recipe".into(),
            ));
        }
        let pixels = match cached {
            Some(pixels) => pixels,
            None => provider.load_proxy(key.clone(), priority).await?,
        };
        let identity = crate::photographic::camera::identity::Identity::proxy(&pixels);
        if !key.matches_proxy(&pixels)
            || identity
                .file()
                .is_some_and(|file| file != key.file().path())
            || !identity.matches_development(key.development())
        {
            return Err(Error::Raw("proxy differs from requested source".into()));
        }
        if recipe.input.is_negative() || recipe.starting_exposure().is_some() {
            return Ok((pixels, recipe.starting_exposure().cloned()));
        }
        let reference = self.reference_exposure();
        if let Some(known) = reference.get() {
            return Ok((pixels, Some(known.clone())));
        }
        let preview = provider.load_preview(key).await;
        let input = recipe.input;
        crate::background::run(move |_| {
            crate::photo_preparation::meter_proxy(&reference, input, &pixels, preview);
            (pixels, reference.get().cloned())
        })
        .await
        .map_err(|_| Error::UnusableSample("proxy preparation worker panicked"))
    }

    pub async fn preview(&self, provider: &dyn SourceProvider) -> crate::source::PreviewResult {
        let (key, _) = self
            .inspect(provider)
            .await
            .map_err(|error| error.to_string())?;
        provider.load_preview(key).await
    }

    pub fn matches(&self, path: &Path, file: &FileKey, record: &ResolvedSource) -> bool {
        self.path() == path
            && self
                .known_development()
                .is_ok_and(|expected| expected == &record.development)
            && self.cached_key().is_some_and(|key| key.file() == file)
    }
}

async fn load_native(
    provider: &dyn SourceProvider,
    key: &SourceKey,
    priority: Priority,
) -> Result<Arc<crate::scan::DevelopedSource>, Error> {
    let source = provider.load_source(key.clone(), priority).await?;
    if !key.matches(&source) {
        return Err(Error::Project(
            "prepared source differs from requested development".into(),
        ));
    }
    Ok(source)
}

/// Acquire physical inputs before resolving the captured photo's exposure.
pub(crate) async fn load_photo(
    provider: &dyn SourceProvider,
    key: SourceKey,
    priority: Priority,
    input: InputInterpretation,
    reference: Arc<OnceLock<ReferenceExposure>>,
) -> Result<PreparedSource, Error> {
    let source = load_native(provider, &key, priority).await?;
    let preview = if !input.is_negative() && reference.get().is_none() {
        provider.load_preview(key.clone()).await
    } else {
        Ok(None)
    };
    let mut proxy = provider.available_proxy(&key);
    if proxy.is_none() && matches!(&preview, Ok(Some(_))) && reference.get().is_none() {
        proxy = Some(provider.load_proxy(key, priority).await?);
    }
    crate::background::run(move |_| {
        crate::photo_preparation::prepare_developed(
            proxy.as_ref(),
            &reference,
            input,
            &source,
            preview,
        )
        .map(|mut prepared| {
            prepared.proxy = prepared.proxy.or(proxy);
            prepared
        })
    })
    .await
    .map_err(|_| Error::UnusableSample("source preparation panicked"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        photo_acquisition::development_request, processing::InputSettings, source::SourceLoader,
    };
    use futures_lite::future::{block_on, poll_once};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn explicit_development_is_loaded_before_checking_negative_compatibility() {
        use crate::source::DevelopmentWhiteBalance;

        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let loader = SourceLoader::new();
        let negative = InputSettings::default().interpretation();
        let reference = |development| {
            CapturedInput::reference(
                raw.path().to_owned(),
                FileKey::new(raw.path()),
                development,
                negative,
                Arc::default(),
            )
        };

        // The physical request is honored even when it cannot supply a negative.
        let as_shot = reference(development_request(InputInterpretation::Digital));
        let (key, _) = block_on(as_shot.inspect(&loader)).unwrap();
        assert_eq!(key.development().mode, DevelopmentWhiteBalance::AsShot);
        assert_eq!(key.development().white_balance, [2., 1., 3., 1.]);
        let developed = block_on(loader.load_source(key, Priority::Foreground)).unwrap();
        assert_eq!(developed.white_balance(), [2., 1., 3., 1.]);
        let result = block_on(as_shot.source(&loader, Priority::Foreground));
        assert!(matches!(result, Err(Error::Raw(message))
            if message == "source white balance differs from input interpretation"));

        let unity = reference(development_request(negative));
        let prepared = block_on(unity.source(&loader, Priority::Foreground)).unwrap();
        assert_eq!(
            prepared.developed().white_balance(),
            crate::source::UNITY_WB
        );
        loader.close();
    }

    #[test]
    fn native_digital_acquisition_does_not_request_a_metering_preview() {
        use crate::source::{PreviewFuture, SourceFuture};

        struct NativeOnly(SourceLoader);

        impl SourceProvider for NativeOnly {
            fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_> {
                self.0.load_source(key, priority)
            }

            fn load_preview(&self, _: SourceKey) -> PreviewFuture<'_> {
                panic!("native acquisition must not start Digital metering");
            }
        }

        let file = crate::raw::fixture::bayer_dng();
        let digital = InputInterpretation::Digital;
        let input = CapturedInput::reference(
            file.path().to_owned(),
            FileKey::new(file.path()),
            development_request(digital),
            digital,
            Arc::default(),
        );
        let provider = NativeOnly(SourceLoader::new());
        let native = block_on(input.native_source(&provider, Priority::Foreground)).unwrap();
        assert_eq!(native.path(), file.path().canonicalize().unwrap());
        assert!(input.reference_exposure().get().is_none());
        provider.0.close();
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
        let source = DevelopedSource::open(file.path(), Some([1.; 4])).unwrap();
        let mut development =
            Development::from_developed(&source, DevelopmentWhiteBalance::AsShot).unwrap();
        development.camera_to_ap1[0][0] *= 1.01;
        let key = SourceKey::new(file.path(), &development);
        assert!(
            !key.matches(&source),
            "control must describe different source pixels"
        );

        let provider = Existing {
            source,
            calls: AtomicUsize::new(0),
        };
        let result = block_on(load_photo(
            &provider,
            key,
            Priority::Foreground,
            Default::default(),
            Arc::default(),
        ));
        assert!(result.is_err());
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn cancelling_actual_camera_capture_waits_for_the_running_worker_and_yields_no_samples() {
        let file = crate::raw::fixture::bayer_dng();
        let input = CapturedInput::reference(
            file.path().to_owned(),
            FileKey::new(file.path()),
            development_request(InputSettings::default()),
            InputSettings::default(),
            Arc::default(),
        );
        let (entered, started) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let provider = SourceLoader::new();
        let mut acquired = block_on(input.source(&provider, Priority::Foreground)).unwrap();
        acquired.capture_observer = Some(Box::new(move || {
            entered.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
        }));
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
        provider.close();
    }
}
