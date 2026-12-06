//! Session-local interpretation-specific developments, independent of pixel retention.
#[cfg(all(feature = "gpu", feature = "raw"))]
use crate::project::Project;
use crate::{
    Error,
    project::{Source, SourceId},
    source::{CaptureTime, Development, DevelopmentWhiteBalance},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub source: SourceId,
    pub origin: PathBuf,
    pub development: Development,
    pub initial_photo: Option<InitialPhoto>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InitialPhoto {
    pub orientation: Option<crate::geometry::Orientation>,
}

impl InitialPhoto {
    pub fn initialize_orientation(self, source: &mut Source) {
        source.orientation = source.orientation.or(self.orientation);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub entries: Vec<Entry>,
}

/// A captured interpretation and its once-recorded result. Equality describes the request,
/// never the changing availability of the resolution.
#[derive(Clone, Debug)]
pub struct Capture {
    definition: Definition,
    // Binding used by recipes and history, not the provider's file-header cache.
    value: Arc<OnceLock<Development>>,
    // A photo's first orientation is shared across interpretation-specific captures.
    initial_photo: Option<Arc<OnceLock<InitialPhoto>>>,
    #[cfg(all(feature = "gpu", feature = "raw"))]
    reference: Arc<OnceLock<crate::exposure_reference::ReferenceExposure>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Definition {
    source: SourceId,
    origin: PathBuf,
    mode: DevelopmentWhiteBalance,
    fixed: Option<Development>,
}

impl PartialEq for Capture {
    fn eq(&self, other: &Self) -> bool {
        self.definition == other.definition
    }
}

impl Capture {
    pub fn for_source(
        source: &Source,
        origin: &Path,
        mode: DevelopmentWhiteBalance,
        metadata: &Metadata,
    ) -> Self {
        let recorded = metadata
            .entries
            .iter()
            .find(|entry| {
                entry.source == source.id
                    && entry.origin == origin
                    && entry.development.mode == mode
            })
            .map(|entry| entry.development.clone());
        let mut capture = Self::new(source.id, origin.to_owned(), mode, recorded);
        let known = metadata
            .entries
            .iter()
            .filter(|entry| entry.source == source.id && entry.origin == origin)
            .find_map(|entry| entry.initial_photo);
        capture.initial_photo = Some(Arc::new(known.map_or_else(OnceLock::new, OnceLock::from)));
        capture
    }

    pub fn fixed(development: Development) -> Self {
        let mut fixed = Self::new(
            SourceId(0),
            PathBuf::new(),
            development.mode,
            Some(development.clone()),
        );
        fixed.definition.fixed = Some(development);
        fixed
    }

    fn new(
        source: SourceId,
        origin: PathBuf,
        mode: DevelopmentWhiteBalance,
        recorded: Option<Development>,
    ) -> Self {
        let value = Arc::new(recorded.map_or_else(OnceLock::new, OnceLock::from));
        Self {
            definition: Definition {
                source,
                origin,
                mode,

                fixed: None,
            },
            value,
            initial_photo: None,
            #[cfg(all(feature = "gpu", feature = "raw"))]
            reference: Arc::default(),
        }
    }

    /// Bind an acquired camera source to this capture, or verify its existing binding.
    #[cfg(feature = "raw")]
    pub fn observe_native(&self, source: &crate::scan::DevelopedSource) -> Result<(), Error> {
        self.require_native_file(source.path())?;
        self.require_native(Development::from_developed(source, self.definition.mode)?)
    }

    #[cfg(feature = "raw")]
    fn require_native_file(&self, path: &Path) -> Result<(), Error> {
        if self.definition.fixed.is_none() && self.definition.origin != path {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "raw")]
    fn require_native(&self, actual: Development) -> Result<(), Error> {
        actual.validate()?;
        if self.definition.fixed.is_none()
            && self
                .definition
                .mode
                .white_balance()
                .is_some_and(|wb| wb != actual.white_balance)
        {
            return Err(Error::Raw(
                "developed source uses a different white balance".into(),
            ));
        }
        let value = self.value.get_or_init(|| actual.clone());
        if value != &actual {
            return Err(Error::Raw(
                "captured recipe differs from developed source".into(),
            ));
        }
        Ok(())
    }

    pub fn initial_photo(&self) -> Option<InitialPhoto> {
        self.initial_photo.as_ref()?.get().copied()
    }

    pub fn orientation(&self, source: &Source) -> Result<crate::geometry::Orientation, Error> {
        if let Some(orientation) = source.orientation {
            return Ok(orientation);
        }
        self.initial_photo()
            .and_then(|photo| photo.orientation)
            .ok_or(Error::UnusableSample(
                "photo orientation has not been acquired",
            ))
    }

    pub fn resolved(&self) -> Result<&Development, Error> {
        self.value.get().ok_or(Error::UnusableSample(
            "source interpretation has not been acquired",
        ))
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) fn with_reference(
        mut self,
        reference: Arc<OnceLock<crate::exposure_reference::ReferenceExposure>>,
    ) -> Self {
        self.reference = reference;
        self
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) fn reference(&self) -> &OnceLock<crate::exposure_reference::ReferenceExposure> {
        &self.reference
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) fn reference_slot(
        &self,
    ) -> Arc<OnceLock<crate::exposure_reference::ReferenceExposure>> {
        self.reference.clone()
    }

    #[cfg(all(feature = "gpu", feature = "raw", feature = "render"))]
    pub(crate) fn origin(&self) -> &Path {
        &self.definition.origin
    }

    #[cfg(all(feature = "gpu", feature = "raw", feature = "render"))]
    pub(crate) fn matches_file(&self, file: &Path) -> bool {
        let origin = &self.definition.origin;
        origin == file
    }

    pub fn mode(&self) -> DevelopmentWhiteBalance {
        self.definition.mode
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub async fn acquire(
        &self,
        provider: &dyn crate::source::SourceProvider,
    ) -> Result<Development, Error> {
        if let Some(value) = self.value.get() {
            return Ok(value.clone());
        }
        Ok(self
            .inspect(provider)
            .await?
            .into_key()
            .development()
            .clone())
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub async fn acquire_capture_time(
        &self,
        provider: &dyn crate::source::SourceProvider,
    ) -> Result<Option<CaptureTime>, Error> {
        Ok(self.inspect(provider).await?.capture_time)
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) async fn inspect(
        &self,
        provider: &dyn crate::source::SourceProvider,
    ) -> Result<crate::source::InspectedHeader, Error> {
        use crate::source::{DevelopmentRequest, FileKey, SourceRequest};
        let path = &self.definition.origin;
        let known = self.value.get();
        let request = DevelopmentRequest::new(self.mode())
            .with_white_balance(known.map(|development| development.white_balance));
        let header = provider
            .inspect(SourceRequest::new(
                path.clone(),
                FileKey::from_locator(path),
                request,
            ))
            .await?;
        let development = header.key().development();
        if self.value.get_or_init(|| development.clone()) != development {
            return Err(Error::Raw(
                "captured recipe differs from source inspection".into(),
            ));
        }
        if let Some(slot) = &self.initial_photo {
            let _ = slot.set(InitialPhoto {
                orientation: header.orientation.as_ref().ok().copied(),
            });
        }
        Ok(header)
    }
}

impl From<Development> for Capture {
    fn from(value: Development) -> Self {
        Self::fixed(value)
    }
}

#[cfg(all(test, feature = "gpu", feature = "raw"))]
mod tests {
    use super::*;
    use crate::source::SourceKey;

    #[test]
    fn later_development_in_another_mode_keeps_the_first_header_facts() {
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let source = Source::new(raw.path().to_owned());
        let store = Store::default();
        let metadata = Metadata::default();
        let digital = store.request(
            &source,
            raw.path(),
            DevelopmentWhiteBalance::AsShot,
            &metadata,
        );
        let film = store.request(
            &source,
            raw.path(),
            DevelopmentWhiteBalance::Unity,
            &metadata,
        );
        let provider = crate::source::SourceLoader::new();
        let as_shot = pollster::block_on(digital.acquire(&provider)).unwrap();
        assert_eq!(as_shot.white_balance, [2., 1., 3., 1.]);
        let first = digital.initial_photo().unwrap();
        assert_eq!(film.initial_photo(), Some(first));

        let unity = pollster::block_on(film.acquire(&provider)).unwrap();
        assert_eq!(unity.white_balance, crate::project::UNITY_WB);
        assert_eq!(film.initial_photo(), Some(first));
    }

    #[test]
    fn cold_acquisition_accepts_the_decoder_layout_and_binds_it_to_the_capture() {
        let raw = crate::raw::fixture::bayer_dng();
        let (resolved, _) = crate::photo_acquisition::open_source(raw.path(), None).unwrap();
        let capture = Capture::for_source(
            &resolved.source,
            raw.path(),
            resolved.development.mode,
            &Metadata::default(),
        );

        let mut shifted = resolved.development.clone();
        shifted.layout.dimensions[0] += 4;
        shifted.layout.active_area[0] += 1;
        assert_ne!(
            SourceKey::new(raw.path(), &shifted),
            SourceKey::new(raw.path(), &resolved.development),
            "different rasters must not reuse cached pixels"
        );
        capture.require_native(shifted.clone()).unwrap();
        assert_eq!(capture.resolved().unwrap(), &shifted);
        assert!(capture.require_native(resolved.development).is_err());
    }
}

#[cfg(all(feature = "gpu", feature = "raw"))]
#[derive(Default)]
pub struct Store {
    values: std::sync::Mutex<Vec<Capture>>,
}

#[cfg(all(feature = "gpu", feature = "raw"))]
impl Store {
    pub fn restored(
        metadata: &Metadata,
        project: &Project,
        origin: impl Fn(SourceId) -> Option<PathBuf>,
    ) -> Self {
        let store = Self::default();
        store.restore(metadata, project, origin);
        store
    }

    pub fn restore(
        &self,
        metadata: &Metadata,
        project: &Project,
        origin: impl Fn(SourceId) -> Option<PathBuf>,
    ) {
        for entry in &metadata.entries {
            if let (Ok(source), Some(origin)) = (project.source(entry.source), origin(entry.source))
            {
                self.request(source, &origin, entry.development.mode, metadata);
            }
        }
    }

    pub fn request(
        &self,
        source: &Source,
        origin: &Path,
        mode: DevelopmentWhiteBalance,
        recorded: &Metadata,
    ) -> Capture {
        let mut values = self.values.lock().unwrap();
        let mut value = Capture::for_source(source, origin, mode, recorded);
        if let Some(existing) = values.iter().find(|existing| **existing == value) {
            if let Ok(development) = value.resolved() {
                let _ = existing.value.set(development.clone());
            }
            return existing.clone();
        }
        if let Some(slot) = values.iter().find_map(|existing| {
            (existing.definition.source == source.id && existing.definition.origin == origin)
                .then(|| existing.initial_photo.clone())
                .flatten()
        }) {
            value.initial_photo = Some(slot);
        }
        values.push(value.clone());
        value
    }

    pub fn initial_photo(&self, source: SourceId, origin: &Path) -> Option<InitialPhoto> {
        self.values
            .lock()
            .unwrap()
            .iter()
            .filter(|capture| {
                capture.definition.source == source && capture.definition.origin == origin
            })
            .find_map(Capture::initial_photo)
    }

    pub fn snapshot(
        &self,
        project: &Project,
        origin: impl Fn(SourceId) -> Option<PathBuf>,
    ) -> Metadata {
        Metadata {
            entries: self
                .values
                .lock()
                .unwrap()
                .iter()
                .filter_map(|value| {
                    let definition = &value.definition;
                    let source = project.source(definition.source).ok()?;
                    if origin(source.id).as_ref() != Some(&definition.origin) {
                        return None;
                    }
                    Some(Entry {
                        source: source.id,
                        origin: definition.origin.clone(),
                        development: value.value.get()?.clone(),
                        initial_photo: value.initial_photo(),
                    })
                })
                .collect(),
        }
    }
}
