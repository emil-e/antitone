//! Resolve physical inputs and attach the captured photo's starting exposure.
use super::{PhotoFacts, ResolvedSource, development_request, resolve_development};
use crate::source::{Development, FileKey, Priority, SourceFile, SourceKey, SourceProvider};
use crate::{
    Error, photo_preparation::PreparedSource, processing::InputInterpretation, project::Source,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug)]
pub struct CapturedInput {
    path: PathBuf,
    input: InputInterpretation,
    record: Arc<Source>,
    facts: Arc<PhotoFacts>,
}

pub struct Acquired {
    prepared: PreparedSource,
    record: ResolvedSource,
    key: SourceKey,
}

impl Acquired {
    pub fn developed(&self) -> &Arc<crate::scan::DevelopedSource> {
        &self.prepared.source
    }

    pub fn into_parts(self) -> (PreparedSource, ResolvedSource, FileKey) {
        (self.prepared, self.record, self.key.file().clone())
    }
}

impl CapturedInput {
    pub fn photo(
        path: PathBuf,
        input: impl Into<InputInterpretation>,
        record: Source,
        facts: Arc<PhotoFacts>,
    ) -> Self {
        Self {
            path,
            input: input.into(),
            record: Arc::new(record),
            facts,
        }
    }

    pub fn same_request(&self, other: &Self) -> bool {
        self.path == other.path
            && self.facts.file == other.facts.file
            && self.input.is_negative() == other.input.is_negative()
            && self.record.id == other.record.id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn cached_key(&self) -> Option<SourceKey> {
        Some(SourceKey::from_file(
            SourceFile::new(self.path.clone(), self.facts.file.clone()),
            self.known_development().ok()?.clone(),
        ))
    }

    pub fn known_development(&self) -> Result<&Development, Error> {
        self.facts.development(development_request(self.input).mode)
    }

    pub async fn source(
        &self,
        provider: &dyn SourceProvider,
        priority: Priority,
    ) -> Result<Acquired, Error> {
        let development =
            resolve_development(provider, &self.facts, development_request(self.input).mode)
                .await
                .map_err(|error| Error::Raw(format!("{}: {error}", self.path().display())))?;
        let orientation = self
            .record
            .require_orientation(self.facts.initial_orientation())
            .map_err(|error| Error::Raw(format!("{}: {error}", self.path().display())))?;
        let key = SourceKey::for_load(&self.path, self.facts.file.clone(), &development);
        let prepared = load_photo(
            provider,
            key.clone(),
            priority,
            self.input,
            self.facts.clone(),
        )
        .await?;
        let mut source = self.record.as_ref().clone();
        source.orientation = Some(orientation);
        let record = ResolvedSource {
            source,
            development: key.development().clone(),
        };
        Ok(Acquired {
            prepared,
            record,
            key,
        })
    }

    pub fn matches(&self, path: &Path, file: &FileKey, record: &ResolvedSource) -> bool {
        self.path() == path
            && self
                .known_development()
                .is_ok_and(|expected| expected == &record.development)
            && &self.facts.file == file
    }
}

/// Acquire physical inputs before resolving the captured photo's exposure.
pub(crate) async fn load_photo(
    provider: &dyn SourceProvider,
    key: SourceKey,
    priority: Priority,
    input: InputInterpretation,
    facts: Arc<PhotoFacts>,
) -> Result<PreparedSource, Error> {
    let source = provider.load_source(key.clone(), priority).await?;
    if !key.matches(&source) {
        return Err(Error::Project(
            "prepared source differs from requested development".into(),
        ));
    }
    let preview = if !input.is_negative() && facts.reference.get().is_none() {
        provider.load_preview(key.clone()).await
    } else {
        Ok(None)
    };
    let mut proxy = provider.available_proxy(&key);
    if proxy.is_none() && matches!(&preview, Ok(Some(_))) && facts.reference.get().is_none() {
        proxy = Some(provider.load_proxy(key, priority).await?);
    }
    crate::background::run(move |_| {
        crate::photo_preparation::prepare_developed(
            proxy.as_ref(),
            &facts.reference,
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
    use futures_lite::future::block_on;

    #[test]
    fn explicit_development_is_loaded_before_checking_negative_compatibility() {
        use crate::source::{DevelopmentWhiteBalance, InspectionRequest};

        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let loader = SourceLoader::new();
        let negative = InputSettings::default().interpretation();
        let inspect = |input| {
            let request = InspectionRequest::new(
                raw.path().to_owned(),
                FileKey::new(raw.path()),
                development_request(input),
            );
            block_on(loader.inspect(request)).unwrap().into_key()
        };
        let prepare = |key: SourceKey| {
            let facts = Arc::new(PhotoFacts::new(key.file().clone(), None));
            block_on(load_photo(
                &loader,
                key,
                Priority::Foreground,
                negative,
                facts,
            ))
        };

        let key = inspect(InputInterpretation::Digital);
        assert_eq!(key.development().mode, DevelopmentWhiteBalance::AsShot);
        assert_eq!(key.development().white_balance, [2., 1., 3., 1.]);
        let developed = block_on(loader.load_source(key.clone(), Priority::Foreground)).unwrap();
        assert_eq!(developed.white_balance(), [2., 1., 3., 1.]);
        assert!(matches!(prepare(key), Err(Error::Raw(message))
            if message == "source white balance differs from input interpretation"));

        let prepared = prepare(inspect(negative)).unwrap();
        assert_eq!(prepared.source.white_balance(), crate::source::UNITY_WB);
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
        let facts = Arc::new(PhotoFacts::new(key.file().clone(), None));
        let result = block_on(load_photo(
            &provider,
            key,
            Priority::Foreground,
            Default::default(),
            facts,
        ));
        assert!(result.is_err());
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
    }
}
