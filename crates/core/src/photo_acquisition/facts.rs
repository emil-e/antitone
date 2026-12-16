//! A registered photograph's bindings, independent of edits and optional pixel retention.

use crate::{
    Error,
    exposure_reference::ReferenceExposure,
    geometry::Orientation,
    image_recipe::SourceBinding,
    source::{Development, DevelopmentWhiteBalance, FileKey, InspectedHeader, SourceKey},
};
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

/// The provider owns decoder facts and joins inspections by file and request. A photograph
/// only binds a development when a consumer of that photograph asks for it. Inspecting the
/// same file as a scanning reference must not initialize a project photograph.
#[derive(Clone, Debug)]
pub struct PhotoFacts {
    pub file: FileKey,
    unity: OnceLock<Arc<Development>>,
    as_shot: OnceLock<Arc<Development>>,
    // The first inspection, including an unavailable pose, wins across both WB policies.
    orientation: OnceLock<Option<Orientation>>,
    pub reference: OnceLock<ReferenceExposure>,
}

impl PhotoFacts {
    pub fn new(file: FileKey, starting_ev: Option<f64>) -> Self {
        Self {
            file,
            unity: OnceLock::new(),
            as_shot: OnceLock::new(),
            orientation: OnceLock::new(),
            reference: starting_ev.map_or_else(OnceLock::new, |ev| {
                OnceLock::from(ReferenceExposure::Recorded(ev))
            }),
        }
    }

    fn slot(&self, mode: DevelopmentWhiteBalance) -> &OnceLock<Arc<Development>> {
        match mode {
            DevelopmentWhiteBalance::Unity => &self.unity,
            DevelopmentWhiteBalance::AsShot => &self.as_shot,
        }
    }

    pub fn development(&self, mode: DevelopmentWhiteBalance) -> Result<&Development, Error> {
        self.slot(mode)
            .get()
            .map(Arc::as_ref)
            .ok_or(Error::UnusableSample(
                "source interpretation has not been acquired",
            ))
    }

    /// No inspection: cache lookups can only use an already bound development.
    pub fn known_key(
        &self,
        locator: &Path,
        mode: DevelopmentWhiteBalance,
    ) -> Result<SourceKey, Error> {
        Ok(SourceKey::for_load(
            locator,
            self.file.clone(),
            self.development(mode)?,
        ))
    }

    pub fn binding(&self, mode: DevelopmentWhiteBalance) -> Result<SourceBinding, Error> {
        Ok(SourceBinding::from_file(
            self.development(mode)?.clone(),
            self.file.path(),
        ))
    }

    pub fn initial_orientation(&self) -> Option<Orientation> {
        self.orientation.get().copied().flatten()
    }

    pub fn bind(&self, development: Development) -> Result<(), Error> {
        let slot = self.slot(development.mode);
        if let Err(other) = slot.set(Arc::new(development))
            && slot.get() != Some(&other)
        {
            return Err(Error::Raw(
                "captured recipe differs from source inspection".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn bind_inspection(
        &self,
        mode: DevelopmentWhiteBalance,
        header: &InspectedHeader,
    ) -> Result<(), Error> {
        if header.key().file() != &self.file || header.key().development().mode != mode {
            return Err(Error::Raw(
                "inspection differs from requested source".into(),
            ));
        }
        self.orientation.get_or_init(|| {
            header
                .capture_flip
                .as_ref()
                .ok()
                .copied()
                .and_then(|flip| crate::raw::photo_orientation_from_libraw_flip(flip).ok())
        });
        self.bind(header.key().development().clone())
    }
}
