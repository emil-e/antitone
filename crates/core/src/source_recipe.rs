//! Resolved source inputs. No pixel lease or device resources are needed to
//! describe the source grid and the camera properties available to interpretation.
#[cfg(feature = "raw")]
use crate::{Error, scan::LoadedCapture};
use crate::{
    capture::{CaptureInfo, camera_basis::CameraTransforms},
    flat_field::FlatField,
    geometry::SourceRegion,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Immutable decoder facts for a recipe. Supplied pixels do not need a file identity.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureBinding {
    info: CaptureInfo,
    file: Option<PathBuf>,
}

impl CaptureBinding {
    pub fn from_file(info: CaptureInfo, file: &Path) -> Self {
        Self {
            info,
            file: Some(file.to_owned()),
        }
    }

    #[cfg(feature = "raw")]
    fn matches_file(&self, path: &Path) -> bool {
        self.file.as_deref().is_none_or(|file| file == path)
    }
}

impl From<CaptureInfo> for CaptureBinding {
    fn from(info: CaptureInfo) -> Self {
        Self { info, file: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceRecipe {
    binding: CaptureBinding,
    correction: Option<Arc<FlatField>>,
}

impl SourceRecipe {
    pub fn capture(binding: CaptureBinding, correction: Option<Arc<FlatField>>) -> Self {
        Self {
            binding,
            correction,
        }
    }

    #[cfg(feature = "raw")]
    pub fn from_capture(capture: &LoadedCapture, correction: Option<Arc<FlatField>>) -> Self {
        Self::capture(
            CaptureBinding::from_file(capture.info().clone(), capture.path()),
            correction,
        )
    }

    #[cfg(feature = "raw")]
    pub fn from_key(key: &crate::capture::CaptureKey) -> Self {
        Self::capture(
            CaptureBinding::from_file(key.info().clone(), key.file().path()),
            None,
        )
    }

    pub fn area(&self) -> SourceRegion {
        self.binding.info.area.into()
    }

    pub fn transforms(&self) -> &CameraTransforms {
        &self.binding.info.transforms
    }

    pub fn correction(&self) -> Option<&Arc<FlatField>> {
        self.correction.as_ref()
    }

    pub fn set_correction(&mut self, field: Option<Arc<FlatField>>) {
        self.correction = field;
    }

    #[cfg(feature = "project")]
    pub(crate) fn is_file_bound(&self) -> bool {
        self.binding.file.is_some()
    }

    #[cfg(feature = "raw")]
    pub fn require_capture(&self, capture: &LoadedCapture) -> Result<(), Error> {
        if !self.binding.matches_file(capture.path()) {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        if &self.binding.info != capture.info() {
            return Err(Error::Raw(
                "captured recipe differs from captured source".into(),
            ));
        }
        Ok(())
    }

    #[cfg(feature = "raw")]
    pub fn matches_key(&self, key: &crate::capture::CaptureKey) -> bool {
        self.binding.matches_file(key.file().path()) && &self.binding.info == key.info()
    }

    #[cfg(all(
        feature = "raw",
        feature = "gpu",
        feature = "render",
        feature = "project"
    ))]
    pub(crate) fn require_sampled(
        &self,
        identity: &crate::photographic::camera::identity::Identity,
    ) -> Result<(), Error> {
        if identity
            .file()
            .is_some_and(|file| !self.binding.matches_file(file))
        {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        if !identity.matches_info(&self.binding.info) {
            return Err(Error::Raw(
                "captured recipe differs from proxy source".into(),
            ));
        }
        Ok(())
    }
}
