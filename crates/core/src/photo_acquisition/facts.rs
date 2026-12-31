//! Registration-specific bindings independent of edits and optional pixel retention.
use crate::{
    Error,
    capture::{CaptureInfo, CaptureKey, FileKey, InspectedHeader},
    exposure_reference::ReferenceExposure,
    geometry::Orientation,
    source_recipe::CaptureBinding,
};
use std::{
    path::Path,
    sync::{Mutex, OnceLock},
};

/// The provider joins inspections by file. Only a request for this registration
/// binds its source: inspecting a scanning reference must not initialize a photograph.
#[derive(Debug)]
pub struct PhotoFacts {
    pub file: FileKey,
    info: OnceLock<CaptureInfo>,
    orientation: OnceLock<Option<Orientation>>,
    pub reference: OnceLock<ReferenceExposure>,
    pub(super) metering: Mutex<()>,
}

impl Clone for PhotoFacts {
    fn clone(&self) -> Self {
        Self {
            file: self.file.clone(),
            info: self.info.clone(),
            orientation: self.orientation.clone(),
            reference: self.reference.clone(),
            metering: Mutex::new(()),
        }
    }
}

impl PhotoFacts {
    pub fn new(file: FileKey, starting_ev: Option<f64>) -> Self {
        Self {
            file,
            info: OnceLock::new(),
            orientation: OnceLock::new(),
            reference: starting_ev.map_or_else(OnceLock::new, |ev| {
                OnceLock::from(ReferenceExposure::Recorded(ev))
            }),
            metering: Mutex::new(()),
        }
    }

    pub fn info(&self) -> Result<&CaptureInfo, Error> {
        self.info
            .get()
            .ok_or(Error::UnusableSample("source has not been inspected"))
    }

    pub fn known_key(&self, locator: &Path) -> Result<CaptureKey, Error> {
        Ok(CaptureKey::for_load(
            locator,
            self.file.clone(),
            self.info()?,
        ))
    }

    pub fn binding(&self) -> Result<CaptureBinding, Error> {
        Ok(CaptureBinding::from_file(
            self.info()?.clone(),
            self.file.path(),
        ))
    }

    pub fn uncorrected_source(&self) -> Result<crate::source_recipe::SourceRecipe, Error> {
        Ok(crate::source_recipe::SourceRecipe::capture(
            self.binding()?,
            None,
        ))
    }

    pub fn initial_orientation(&self) -> Option<Orientation> {
        self.orientation.get().copied().flatten()
    }

    pub fn bind(&self, info: CaptureInfo) -> Result<(), Error> {
        if let Err(other) = self.info.set(info)
            && self.info.get() != Some(&other)
        {
            return Err(Error::Raw(
                "captured recipe differs from source inspection".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn bind_inspection(&self, header: &InspectedHeader) -> Result<(), Error> {
        if header.key().file() != &self.file {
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
        self.bind(header.key().info().clone())
    }
}
