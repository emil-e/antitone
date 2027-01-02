//! Registration-specific bindings independent of edits and optional pixel retention.
use crate::{
    Error,
    capture::{CaptureInfo, CaptureKey, FileKey},
    exposure_reference::ReferenceExposure,
    geometry::Orientation,
    source_recipe::{Inputs, SourceKey, SourceRecipe},
};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug)]
struct Inspection {
    key: SourceKey,
    orientation: Option<Orientation>,
}

/// All headers belong to a single registration. A failed constituent must not
/// leave enough partial information for a photograph to look ready.
#[derive(Debug)]
pub struct PhotoFacts {
    files: Inputs<FileKey>,
    inspection: OnceLock<Inspection>,
    pub reference: OnceLock<ReferenceExposure>,
    pub(super) metering: Mutex<()>,
}

impl Clone for PhotoFacts {
    fn clone(&self) -> Self {
        Self {
            files: self.files.clone(),
            inspection: self.inspection.clone(),
            reference: self.reference.clone(),
            metering: Mutex::new(()),
        }
    }
}

impl PhotoFacts {
    pub fn new(file: FileKey, starting_ev: Option<f64>) -> Self {
        Self::from_files(Inputs::Capture(file), starting_ev)
    }

    pub fn from_files(files: Inputs<FileKey>, starting_ev: Option<f64>) -> Self {
        let reference = match &files {
            Inputs::Capture(_) => starting_ev.map(ReferenceExposure::Recorded),
            // No embedded JPEG describes the result of combining three exposures.
            Inputs::Rgb(_) => Some(ReferenceExposure::Unavailable(
                crate::exposure_reference::UnavailableReference::NoUsablePreview,
            )),
        };
        Self {
            files,
            inspection: OnceLock::new(),
            reference: reference.map_or_else(OnceLock::new, OnceLock::from),
            metering: Mutex::new(()),
        }
    }

    pub fn files(&self) -> &Inputs<FileKey> {
        &self.files
    }

    pub fn known_key(&self) -> Result<&SourceKey, Error> {
        self.inspection
            .get()
            .map(|inspection| &inspection.key)
            .ok_or(Error::UnusableSample("source has not been inspected"))
    }

    pub fn matches_key(&self, key: &SourceKey) -> bool {
        self.known_key().is_ok_and(|known| known == key)
    }

    pub fn uncorrected_source(&self) -> Result<SourceRecipe, Error> {
        Ok(SourceRecipe::from_key(self.known_key()?))
    }

    pub fn initial_orientation(&self) -> Option<Orientation> {
        self.inspection.get()?.orientation
    }

    pub fn bind(&self, info: CaptureInfo) -> Result<(), Error> {
        self.bind_inspection(
            CaptureKey::from_file(self.files.first().clone(), info).into(),
            None,
        )
    }

    pub(super) fn bind_inspection(
        &self,
        key: SourceKey,
        orientation: Option<Orientation>,
    ) -> Result<(), Error> {
        if !self
            .files
            .corresponds(key.inputs(), |file, capture| file == capture.file())
        {
            return Err(Error::Raw(
                "inspection differs from requested source".into(),
            ));
        }
        if let Err(other) = self.inspection.set(Inspection { key, orientation })
            && !self.matches_key(&other.key)
        {
            return Err(Error::Raw(
                "captured recipe differs from source inspection".into(),
            ));
        }
        Ok(())
    }
}
