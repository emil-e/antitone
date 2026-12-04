//! Session-local interpretation-specific developments, independent of pixel retention.
#[cfg(all(feature = "gpu", feature = "raw"))]
use crate::project::Project;
use crate::{
    Error,
    project::{DevelopmentWhiteBalance, Source, SourceId},
    source::Development,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub source: SourceId,
    pub development: Development,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub entries: Vec<Entry>,
}

pub(crate) fn require_active_area(declared: [u32; 4], actual: &Development) -> Result<(), Error> {
    if declared != actual.layout.active_area {
        return Err(Error::Project(
            "source geometry differs from the saved photograph's active area".into(),
        ));
    }
    Ok(())
}

/// A captured interpretation and its once-recorded result. Equality describes the request,
/// never the changing availability of the resolution.
#[derive(Clone, Debug)]
pub struct Capture {
    definition: Definition,
    value: Arc<OnceLock<Development>>,
    #[cfg(all(feature = "gpu", feature = "raw"))]
    preview: Arc<OnceLock<crate::raw::SourcePreview>>,
    #[cfg(all(feature = "gpu", feature = "raw"))]
    reference: Arc<OnceLock<crate::exposure_reference::ReferenceExposure>>,
    #[cfg(all(feature = "gpu", feature = "raw"))]
    resolving: Arc<std::sync::Mutex<Option<Resolution>>>,
}

#[derive(Clone, Debug, PartialEq)]
struct Definition {
    source: SourceId,
    origin: PathBuf,
    active_area: [u32; 4],
    mode: DevelopmentWhiteBalance,
    requested_wb: Option<[f64; 4]>,
    fixed: Option<Development>,
}

#[cfg(all(feature = "gpu", feature = "raw"))]
type Resolution = futures_util::future::Shared<
    futures_util::future::BoxFuture<'static, Result<Development, Error>>,
>;

impl PartialEq for Capture {
    fn eq(&self, other: &Self) -> bool {
        self.definition == other.definition
    }
}

fn requested_white_balance(source: &Source, mode: DevelopmentWhiteBalance) -> Option<[f64; 4]> {
    if source.development_wb == mode {
        Some(source.white_balance)
    } else {
        mode.white_balance()
    }
}

impl Capture {
    pub fn for_source(
        source: &Source,
        origin: &Path,
        mode: DevelopmentWhiteBalance,
        metadata: &Metadata,
    ) -> Self {
        let requested_wb = requested_white_balance(source, mode);
        let recorded = metadata
            .entries
            .iter()
            .find(|entry| {
                entry.source == source.id
                    && entry.development.mode == mode
                    && require_active_area(source.active_area, &entry.development).is_ok()
                    && requested_wb.is_none_or(|wb| entry.development.white_balance == wb)
            })
            .map(|entry| entry.development.clone());
        Self::new(
            source.id,
            origin.to_owned(),
            source.active_area,
            mode,
            requested_wb,
            recorded,
        )
    }

    pub fn fixed(development: Development) -> Self {
        let mut fixed = Self::new(
            SourceId(0),
            PathBuf::new(),
            development.layout.active_area,
            development.mode,
            Some(development.white_balance),
            Some(development.clone()),
        );
        fixed.definition.fixed = Some(development);
        fixed
    }

    fn new(
        source: SourceId,
        origin: PathBuf,
        active_area: [u32; 4],
        mode: DevelopmentWhiteBalance,
        requested_wb: Option<[f64; 4]>,
        recorded: Option<Development>,
    ) -> Self {
        let value = Arc::new(recorded.map_or_else(OnceLock::new, OnceLock::from));
        Self {
            definition: Definition {
                source,
                origin,
                active_area,
                mode,
                requested_wb,
                fixed: None,
            },
            value,
            #[cfg(all(feature = "gpu", feature = "raw"))]
            preview: Arc::default(),
            #[cfg(all(feature = "gpu", feature = "raw"))]
            reference: Arc::default(),
            #[cfg(all(feature = "gpu", feature = "raw"))]
            resolving: Arc::default(),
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
        require_active_area(self.definition.active_area, &actual)?;
        if self
            .definition
            .requested_wb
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
    pub fn active_area(&self) -> [u32; 4] {
        self.definition.active_area
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) async fn acquire(&self) -> Result<Development, Error> {
        if let Some(value) = self.value.get() {
            return Ok(value.clone());
        }
        self.resolve_header().await
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub fn source_preview(&self) -> Option<crate::raw::SourcePreview> {
        self.preview.get().copied()
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub fn observe_preview(&self, preview: crate::raw::SourcePreview) {
        let _ = self.preview.set(preview);
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) async fn acquire_preview(&self) -> Result<(), Error> {
        if self.preview.get().is_none() {
            self.resolve_header().await?;
        }
        Ok(())
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    async fn resolve_header(&self) -> Result<Development, Error> {
        use futures_util::FutureExt;
        let resolution = {
            let mut resolving = self.resolving.lock().unwrap();
            resolving
                .get_or_insert_with(|| {
                    let path = self.definition.origin.clone();
                    let requested_wb = self.definition.requested_wb;
                    let active_area = self.definition.active_area;
                    let mode = self.definition.mode;
                    let value = self.value.clone();
                    let known = value.get().cloned();
                    let preview = self.preview.clone();
                    async move {
                        let (development, viewing) = crate::background::run(move |_| {
                            let wb = known
                                .as_ref()
                                .map(|development| development.white_balance)
                                .or(requested_wb);
                            let (raw, development) = Development::read_header(&path, mode, wb)?;
                            require_active_area(active_area, &development)?;
                            if known.as_ref().is_some_and(|known| known != &development) {
                                return Err(Error::UnusableSample(
                                    "source viewing metadata differs from its recorded development",
                                ));
                            }
                            let viewing = raw.metadata().source_preview(development.white_balance);
                            Ok::<_, Error>((development, viewing))
                        })
                        .await
                        .map_err(|_| {
                            Error::UnusableSample("source interpretation worker panicked")
                        })??;
                        if value.get_or_init(|| development.clone()) != &development {
                            return Err(Error::Raw(
                                "captured recipe differs from source inspection".into(),
                            ));
                        }
                        let _ = preview.set(viewing);
                        Ok(value
                            .get()
                            .expect("successful development resolution")
                            .clone())
                    }
                    .boxed()
                    .shared()
                })
                .clone()
        };
        let result = resolution.clone().await;
        if result.is_err() {
            let mut resolving = self.resolving.lock().unwrap();
            if resolving
                .as_ref()
                .is_some_and(|current| current.ptr_eq(&resolution))
            {
                resolving.take();
            }
        }
        result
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
    fn only_the_saved_active_rectangle_constrains_cold_acquisition() {
        let raw = crate::raw::fixture::bayer_dng();
        let (resolved, _) = crate::source::open_source(raw.path(), None).unwrap();
        let capture = Capture::for_source(
            &resolved.source,
            raw.path(),
            resolved.development.mode,
            &Metadata::default(),
        );

        let mut shifted = resolved.development.clone();
        shifted.layout.dimensions[0] += 4;
        shifted.layout.active_area[0] += 1;
        assert!(capture.require_native(shifted).is_err());
        assert!(capture.resolved().is_err());

        let mut padded = resolved.development.clone();
        padded.layout.dimensions[0] += 4;
        assert_ne!(
            SourceKey::new(raw.path(), &padded),
            SourceKey::new(raw.path(), &resolved.development),
            "different rasters must not reuse cached pixels"
        );
        capture.require_native(padded.clone()).unwrap();
        assert_eq!(capture.resolved().unwrap(), &padded);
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
        let value = Capture::for_source(source, origin, mode, recorded);
        if let Some(existing) = values.iter().find(|existing| **existing == value) {
            if let Ok(development) = value.resolved() {
                let _ = existing.value.set(development.clone());
            }
            return existing.clone();
        }
        values.push(value.clone());
        value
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
                    if origin(source.id).as_ref() != Some(&definition.origin)
                        || source.active_area != definition.active_area
                        || requested_white_balance(source, definition.mode)
                            != definition.requested_wb
                    {
                        return None;
                    }
                    Some(Entry {
                        source: source.id,
                        development: value.value.get()?.clone(),
                    })
                })
                .collect(),
        }
    }
}
