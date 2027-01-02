//! Resolved source inputs. No pixel lease or device resources are needed to
//! describe the source grid and the camera properties available to interpretation.
#[cfg(all(
    feature = "raw",
    feature = "gpu",
    feature = "render",
    feature = "project"
))]
use crate::Error;
use crate::{
    capture::{CaptureInfo, camera_basis::CameraTransforms},
    flat_field::FlatField,
    geometry::SourceRegion,
    processing::InputBasis,
};
use std::sync::Arc;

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

fn scan_basis(capture: Option<&CaptureInfo>) -> InputBasis {
    match capture {
        Some(info) => InputBasis::Capture {
            matrix: info.transforms.unity,
            acquisition: info.acquisition,
        },
        None => InputBasis::SummedRgb,
    }
}

/// A file-backed recipe shares the inspected inputs with acquisition.
/// Supplied camera samples have colour and framing but no file identity.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    #[cfg(feature = "raw")]
    Original(SourceKey),
    Supplied(Arc<Inputs<CaptureInfo>>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceRecipe {
    source: Source,
    correction: Option<Arc<FlatField>>,
}

impl SourceRecipe {
    pub fn supplied(inputs: Inputs<CaptureInfo>) -> Result<Self, crate::Error> {
        inputs.require_frame(|info| info.area)?;
        Ok(Self {
            source: Source::Supplied(Arc::new(inputs)),
            correction: None,
        })
    }

    pub fn supplied_capture(info: CaptureInfo, correction: Option<Arc<FlatField>>) -> Self {
        Self {
            source: Source::Supplied(Arc::new(Inputs::Capture(info))),
            correction,
        }
    }

    pub fn area(&self) -> SourceRegion {
        match &self.source {
            #[cfg(feature = "raw")]
            Source::Original(key) => key.area().into(),
            Source::Supplied(inputs) => inputs.first().area.into(),
        }
    }

    #[cfg(all(
        feature = "gpu",
        any(feature = "raw", all(test, feature = "render", feature = "project"))
    ))]
    pub(crate) fn source_gain(&self) -> f64 {
        match &self.source {
            #[cfg(feature = "raw")]
            Source::Original(key) => key.inputs().source_gain(),
            Source::Supplied(inputs) => inputs.source_gain(),
        }
    }

    pub fn scan_basis(&self) -> InputBasis {
        match &self.source {
            #[cfg(feature = "raw")]
            Source::Original(key) => key.scan_basis(),
            Source::Supplied(inputs) => scan_basis(inputs.single()),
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
        match &self.source {
            #[cfg(feature = "raw")]
            Source::Original(key) => key.transforms(),
            Source::Supplied(inputs) => inputs.single().map_or(&*RGB_VIEW, |info| &info.transforms),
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
        let layout = source.inputs(|_| ());
        let matches = match &self.source {
            #[cfg(feature = "raw")]
            Source::Original(key) => key.inputs().corresponds(&layout, |_, _| true),
            Source::Supplied(inputs) => inputs.corresponds(&layout, |_, _| true),
        };
        if !matches {
            return Err(crate::Error::InvalidParameter(
                "source construction differs from photo",
            ));
        }
        Ok(())
    }

    #[cfg(feature = "project")]
    pub(crate) fn is_file_bound(&self) -> bool {
        match self.source {
            #[cfg(feature = "raw")]
            Source::Original(_) => true,
            Source::Supplied(_) => false,
        }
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
        let (file, info) = match &self.source {
            Source::Original(key) => key
                .inputs()
                .single()
                .map(|capture| (Some(capture.file()), capture.info())),
            Source::Supplied(inputs) => inputs.single().map(|info| (None, info)),
        }
        .ok_or_else(|| Error::Raw("expected a constructed RGB proxy".into()))?;
        if file
            .zip(identity.file())
            .is_some_and(|(file, actual)| file != actual)
        {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        if !identity.matches_info(info) {
            return Err(Error::Raw(
                "captured recipe differs from proxy source".into(),
            ));
        }
        Ok(())
    }
}
