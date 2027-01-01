//! Resolved source inputs. No pixel lease or device resources are needed to
//! describe the source grid and the camera properties available to interpretation.
#[cfg(feature = "raw")]
use crate::{Error, scan::LoadedCapture};
use crate::{
    capture::{CaptureInfo, camera_basis::CameraTransforms},
    flat_field::FlatField,
    geometry::SourceRegion,
    processing::InputBasis,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

mod inputs;
pub use inputs::Inputs;
#[cfg(feature = "raw")]
mod native;
#[cfg(feature = "raw")]
pub use native::{LoadedSource, SourceKey, SourcePixels};

// Treat the three measured intensities as linear sRGB for viewing. No display
// transform participates in combining camera channels or measuring film base.
static RGB_VIEW: std::sync::LazyLock<CameraTransforms> = std::sync::LazyLock::new(|| {
    let unity = InputBasis::SummedRgb.matrix();
    CameraTransforms {
        unity,
        as_shot: Some(unity),
        daylight: Some(unity),
    }
});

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
    binding: Inputs<CaptureBinding>,
    correction: Option<Arc<FlatField>>,
}

impl SourceRecipe {
    pub fn from_bindings(binding: Inputs<CaptureBinding>) -> Result<Self, crate::Error> {
        binding.require_frame(|capture| capture.info.area)?;
        Ok(Self {
            binding,
            correction: None,
        })
    }

    pub fn capture(binding: CaptureBinding, correction: Option<Arc<FlatField>>) -> Self {
        Self {
            binding: Inputs::Capture(binding),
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

    pub fn area(&self) -> SourceRegion {
        self.binding.first().info.area.into()
    }

    /// Nominal camera-light envelope after source construction, before correction.
    #[cfg(all(
        feature = "gpu",
        any(feature = "raw", all(test, feature = "render", feature = "project"))
    ))]
    pub(crate) fn source_gain(&self) -> f64 {
        self.binding.source_gain()
    }

    pub fn scan_basis(&self) -> InputBasis {
        match &self.binding {
            Inputs::Capture(binding) => InputBasis::Capture {
                matrix: binding.info.transforms.unity,
                acquisition: binding.info.acquisition,
            },
            Inputs::Rgb(_) => InputBasis::SummedRgb,
        }
    }

    #[cfg(any(feature = "project", feature = "raw"))]
    pub(crate) fn input_basis(
        &self,
        input: crate::processing::InputInterpretation,
        reference_ev: Option<f64>,
    ) -> Result<InputBasis, crate::Error> {
        if input.is_negative() {
            Ok(self.scan_basis())
        } else {
            Ok(input.camera_matrix(self.transforms(), reference_ev)?.into())
        }
    }

    pub fn transforms(&self) -> &CameraTransforms {
        match &self.binding {
            Inputs::Capture(binding) => &binding.info.transforms,
            Inputs::Rgb(_) => &RGB_VIEW,
        }
    }

    pub fn correction(&self) -> Option<&Arc<FlatField>> {
        self.correction.as_ref()
    }

    pub fn set_correction(&mut self, field: Option<Arc<FlatField>>) {
        self.correction = field;
    }

    #[cfg(feature = "project")]
    pub(crate) fn require_layout(
        &self,
        source: &crate::project::Source,
    ) -> Result<(), crate::Error> {
        if !self
            .binding
            .corresponds(&source.inputs(|_| ()), |_, _| true)
        {
            return Err(crate::Error::InvalidParameter(
                "source construction differs from photo",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "project")]
    pub(crate) fn is_file_bound(&self) -> bool {
        self.binding.first().file.is_some()
    }

    #[cfg(feature = "raw")]
    pub fn require_capture(&self, capture: &LoadedCapture) -> Result<(), Error> {
        self.require_source(capture)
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
        if let crate::photographic::camera::identity::Identity::Source(key) = identity {
            return self
                .matches_key(key)
                .then_some(())
                .ok_or_else(|| Error::Raw("proxy belongs to a different source".into()));
        }
        let Inputs::Capture(binding) = &self.binding else {
            return Err(Error::Raw("expected a constructed RGB proxy".into()));
        };
        if identity
            .file()
            .is_some_and(|file| !binding.matches_file(file))
        {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        if !identity.matches_info(&binding.info) {
            return Err(Error::Raw(
                "captured recipe differs from proxy source".into(),
            ));
        }
        Ok(())
    }
}
