//! Captured photographic intent, independent of execution quality and output target.
use crate::{
    Error,
    capture::CaptureInfo,
    exposure_reference::ReferenceExposure,
    flat_field::FlatField,
    geometry::{Composition, Orientation},
    grade::GradingSnapshot,
    processing::{Calibration, FilmBaseline, FilmNoiseReduction, InputInterpretation, Negative},
    project::{Photo, PhotoId, Project, Source},
    repair::Repair,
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

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub fn matches_file(&self, path: &Path) -> bool {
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
    pub binding: CaptureBinding,
    pub input: SourceInput,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SourceInput {
    Digital {
        reference: Option<ReferenceExposure>,
    },
    Scan {
        correction: Option<Arc<FlatField>>,
        interpretation: Negative<Option<Calibration>>,
    },
}

/// Complete photographic intent. Owners construct a value before sharing its snapshot;
/// graph operations capture their arguments rather than following subsequent edits.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageRecipe {
    pub neutral: SourceRecipe,
    pub denoise: Option<FilmNoiseReduction>,
    /// Captured pre-photo controls. Digital captures the neutral transform.
    pub baseline: FilmBaseline,
    pub grade: GradingSnapshot,
    pub composition: Composition,
    pub grain: crate::photographic::stages::grain::GrainSettings,
    pub grain_seed: u64,
    pub halation: crate::photographic::stages::halation::HalationSettings,
    pub treatments: crate::colour_treatments::Treatments,
    pub repairs: Vec<Repair>,
}

impl SourceRecipe {
    pub fn new(
        binding: CaptureBinding,
        input: InputInterpretation,
        reference: Option<ReferenceExposure>,
        correction: Option<Arc<FlatField>>,
    ) -> Self {
        let input = match input {
            InputInterpretation::Digital => SourceInput::Digital { reference },
            InputInterpretation::Negative(interpretation) => SourceInput::Scan {
                correction,
                interpretation,
            },
        };
        Self { binding, input }
    }

    pub fn input(&self) -> InputInterpretation {
        match self.input {
            SourceInput::Digital { .. } => InputInterpretation::Digital,
            SourceInput::Scan { interpretation, .. } => {
                InputInterpretation::Negative(interpretation)
            }
        }
    }

    pub fn correction(&self) -> Option<&Arc<FlatField>> {
        match &self.input {
            SourceInput::Scan { correction, .. } => correction.as_ref(),
            SourceInput::Digital { .. } => None,
        }
    }

    pub fn set_correction(&mut self, field: Option<Arc<FlatField>>) {
        if let SourceInput::Scan { correction, .. } = &mut self.input {
            *correction = field;
        }
    }

    #[cfg(feature = "raw")]
    pub fn require_capture(&self, capture: &crate::scan::LoadedCapture) -> Result<(), Error> {
        let binding = &self.binding;
        if !binding.matches_file(capture.path()) {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        if binding.info() != capture.info() {
            return Err(Error::Raw(
                "captured recipe differs from captured source".into(),
            ));
        }
        Ok(())
    }

    pub fn starting_exposure(&self) -> Option<&ReferenceExposure> {
        match &self.input {
            SourceInput::Digital { reference } => reference.as_ref(),
            SourceInput::Scan { .. } => None,
        }
    }

    #[cfg(feature = "raw")]
    pub(crate) fn supply_reference(&mut self, available: Option<&ReferenceExposure>) {
        if let SourceInput::Digital { reference } = &mut self.input
            && reference.is_none()
        {
            *reference = available.cloned();
        }
    }

    pub(crate) fn require_starting_exposure(&self) -> Result<(), Error> {
        if self.binding.file.is_some()
            && matches!(self.input, SourceInput::Digital { .. })
            && self.starting_exposure().is_none()
        {
            return Err(Error::UnusableSample(
                "Digital source is still awaiting its starting exposure",
            ));
        }
        Ok(())
    }

    pub fn processing_transform(&self) -> Result<(InputInterpretation, glam::DMat3), Error> {
        self.require_starting_exposure()?;
        let input = self.input();
        let matrix = input.camera_matrix(
            &self.binding.info().transforms,
            self.starting_exposure().map(|reference| reference.ev()),
        )?;
        Ok((input, matrix))
    }
}

impl ImageRecipe {
    /// Attach an acquired reference to a new snapshot when one was not already supplied.
    #[cfg(feature = "raw")]
    pub fn with_acquired_reference(
        &self,
        capture: &crate::scan::LoadedCapture,
        available: Option<&crate::exposure_reference::ReferenceExposure>,
    ) -> Result<Self, Error> {
        self.neutral.require_capture(capture)?;
        let mut recipe = self.clone();
        recipe.neutral.supply_reference(available);
        Ok(recipe)
    }

    pub fn noise_reduction(&self) -> Option<FilmNoiseReduction> {
        self.denoise.filter(|_| self.neutral.input().is_negative())
    }
}

impl Project {
    /// Bind accepted edits to the original source frame and colour transforms.
    pub fn image_recipe(&self, id: PhotoId, binding: CaptureBinding) -> Result<ImageRecipe, Error> {
        let photo = self.photo(id)?;
        self.image_recipe_with_reference(photo, binding, None, None)
    }

    #[cfg(feature = "raw")]
    pub fn image_recipe_for_capture(
        &self,
        id: PhotoId,
        pixels: &crate::scan::LoadedCapture,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
    ) -> Result<ImageRecipe, Error> {
        let photo = self.photo(id)?;
        let binding = CaptureBinding::from_file(pixels.info().clone(), pixels.path());
        let orientation = pixels
            .capture_flip()
            .ok()
            .and_then(|flip| crate::raw::photo_orientation_from_libraw_flip(flip).ok());
        self.image_recipe_with_reference(photo, binding, reference, orientation)
    }

    pub fn image_recipe_with_reference(
        &self,
        photo: &Photo,
        binding: CaptureBinding,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
        orientation: Option<Orientation>,
    ) -> Result<ImageRecipe, Error> {
        let active_area = binding.info().area.into();
        photo.repairs.require_area(active_area)?;
        let orientation = crate::project::require_orientation(photo.orientation, orientation)?;
        let Source::Capture(capture) = &photo.source;
        let reference = capture
            .starting_ev
            .map(crate::exposure_reference::ReferenceExposure::Recorded)
            .or(reference);
        Ok(ImageRecipe {
            neutral: SourceRecipe::new(
                binding,
                self.input.interpretation(),
                reference,
                self.input.flat_field().map(|field| field.map.clone()),
            ),
            denoise: self.input.noise_reduction(),
            baseline: self.input.film_baseline(),
            grade: photo.grade_snapshot().with_project_grade(self.grade)?,
            composition: Composition::with_crop(
                active_area,
                self.input.scan_orientation(),
                orientation,
                photo.crop,
            )?,
            grain: self.rendering.grain,
            grain_seed: photo.id.0,
            halation: self.rendering.halation,
            treatments: self.rendering.treatments(),
            repairs: photo.repairs.repairs().to_vec(),
        })
    }
}
