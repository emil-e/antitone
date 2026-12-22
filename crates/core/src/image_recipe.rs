//! Captured photographic intent, independent of execution quality and output target.
use crate::{
    Error,
    exposure_reference::ReferenceExposure,
    flat_field::FlatField,
    geometry::{Composition, Orientation},
    grade::GradingSnapshot,
    processing::{Calibration, FilmBaseline, FilmNoiseReduction, InputInterpretation, Negative},
    project::{Project, Source, SourceId},
    repair::Repair,
    source::Development,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) mod quality;

/// Immutable decoder facts for a recipe. Supplied pixels do not need a file identity.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceBinding {
    development: Development,
    file: Option<PathBuf>,
}

impl SourceBinding {
    pub fn from_file(development: Development, file: &Path) -> Self {
        Self {
            development,
            file: Some(file.to_owned()),
        }
    }

    pub fn development(&self) -> &Development {
        &self.development
    }

    pub fn matches_file(&self, path: &Path) -> bool {
        self.file.as_deref().is_none_or(|file| file == path)
    }
}

impl From<Development> for SourceBinding {
    fn from(development: Development) -> Self {
        Self {
            development,
            file: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SourceRecipe {
    pub binding: SourceBinding,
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
        binding: SourceBinding,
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

    /// Check the acquired camera basis against the recipe's registered development and input.
    #[cfg(feature = "raw")]
    pub fn require_source(&self, source: &crate::scan::DevelopedSource) -> Result<(), Error> {
        crate::photo_acquisition::require_compatible_white_balance(
            crate::photo_acquisition::development_request(self.input()),
            source.white_balance(),
        )?;
        let binding = &self.binding;
        if !binding.matches_file(source.path()) {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        let expected = binding.development();
        if &Development::from_developed(source, expected.mode)? != expected {
            return Err(Error::Raw(
                "captured recipe differs from developed source".into(),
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
        let matrix = input.positive_matrix(
            glam::DMat3::from_cols_array_2d(&self.binding.development().camera_to_ap1),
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
        source: &crate::scan::DevelopedSource,
        available: Option<&crate::exposure_reference::ReferenceExposure>,
    ) -> Result<Self, Error> {
        self.neutral.require_source(source)?;
        let mut recipe = self.clone();
        recipe.neutral.supply_reference(available);
        Ok(recipe)
    }

    pub fn noise_reduction(&self) -> Option<FilmNoiseReduction> {
        self.denoise.filter(|_| self.neutral.input().is_negative())
    }
}

impl Project {
    /// Bind accepted edits to an explicitly supplied development.
    pub fn image_recipe(&self, id: SourceId, binding: SourceBinding) -> Result<ImageRecipe, Error> {
        let source = self.source(id)?;
        self.image_recipe_with_reference(source, binding, None, None)
    }

    #[cfg(feature = "raw")]
    pub fn image_recipe_for_native(
        &self,
        id: SourceId,
        pixels: &crate::scan::DevelopedSource,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
    ) -> Result<ImageRecipe, Error> {
        let source = self.source(id)?;
        let development = Development::from_developed(
            pixels,
            crate::photo_acquisition::development_request(&self.input).mode,
        )?;
        let binding = SourceBinding::from_file(development, pixels.path());
        let orientation = source
            .orientation
            .or_else(|| crate::raw::photo_orientation(&pixels.metadata()).ok());
        self.image_recipe_with_reference(source, binding, reference, orientation)
    }

    pub fn image_recipe_with_reference(
        &self,
        source: &Source,
        binding: SourceBinding,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
        orientation: Option<Orientation>,
    ) -> Result<ImageRecipe, Error> {
        let active_area = binding.development().layout.active_area.into();
        source.repairs.require_area(active_area)?;
        let orientation = crate::project::require_orientation(source.orientation, orientation)?;
        let reference = source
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
            grade: source.grade_snapshot().with_project_grade(self.grade)?,
            composition: Composition::with_crop(
                active_area,
                self.input.scan_orientation(),
                orientation,
                source.crop,
            )?,
            grain: self.rendering.grain,
            grain_seed: source.id.0,
            halation: self.rendering.halation,
            treatments: self.rendering.treatments(),
            repairs: source.repairs.repairs().to_vec(),
        })
    }
}
