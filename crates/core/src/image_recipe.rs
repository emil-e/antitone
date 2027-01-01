//! Captured photographic intent, independent of execution quality and output target.
use crate::{
    Error,
    exposure_reference::ReferenceExposure,
    geometry::{Composition, Orientation},
    grade::GradingSnapshot,
    processing::{Calibration, FilmBaseline, FilmNoiseReduction, InputInterpretation, Negative},
    project::{Photo, PhotoId, Project},
    repair::Repair,
    source_recipe::{CaptureBinding, SourceRecipe},
};

/// The unrepaired positive. Donor search and grading share this prefix.
#[derive(Clone, Debug, PartialEq)]
pub struct NeutralRecipe {
    pub source: SourceRecipe,
    pub interpretation: Interpretation,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Interpretation {
    Digital {
        reference: Option<ReferenceExposure>,
    },
    Negative(Negative<Option<Calibration>>),
}

/// Complete photographic intent. Owners construct a value before sharing its snapshot;
/// graph operations capture their arguments rather than following subsequent edits.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageRecipe {
    pub neutral: NeutralRecipe,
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

impl NeutralRecipe {
    pub fn new(
        source: SourceRecipe,
        input: InputInterpretation,
        reference: Option<ReferenceExposure>,
    ) -> Self {
        let interpretation = match input {
            InputInterpretation::Digital => Interpretation::Digital { reference },
            InputInterpretation::Negative(negative) => Interpretation::Negative(negative),
        };
        Self {
            source,
            interpretation,
        }
    }

    pub fn input(&self) -> InputInterpretation {
        match self.interpretation {
            Interpretation::Digital { .. } => InputInterpretation::Digital,
            Interpretation::Negative(negative) => InputInterpretation::Negative(negative),
        }
    }

    pub fn starting_exposure(&self) -> Option<&ReferenceExposure> {
        match &self.interpretation {
            Interpretation::Digital { reference } => reference.as_ref(),
            Interpretation::Negative(_) => None,
        }
    }

    #[cfg(feature = "raw")]
    pub(crate) fn supply_reference(&mut self, available: Option<&ReferenceExposure>) {
        if let Interpretation::Digital { reference } = &mut self.interpretation
            && reference.is_none()
        {
            *reference = available.cloned();
        }
    }

    pub(crate) fn require_starting_exposure(&self) -> Result<(), Error> {
        if self.source.is_file_bound()
            && matches!(
                self.interpretation,
                Interpretation::Digital { reference: None }
            )
        {
            return Err(Error::UnusableSample(
                "Digital source is still awaiting its starting exposure",
            ));
        }
        Ok(())
    }

    pub fn processing_transform(
        &self,
    ) -> Result<(InputInterpretation, crate::processing::InputBasis), Error> {
        self.require_starting_exposure()?;
        let input = self.input();
        let basis = self.source.input_basis(
            input,
            self.starting_exposure().map(|reference| reference.ev()),
        )?;
        Ok((input, basis))
    }
}

impl ImageRecipe {
    /// Attach an acquired reference to a new snapshot when one was not already supplied.
    #[cfg(feature = "raw")]
    pub fn with_acquired_reference(
        &self,
        capture: &impl crate::source_recipe::SourcePixels,
        available: Option<&crate::exposure_reference::ReferenceExposure>,
    ) -> Result<Self, Error> {
        self.neutral.source.require_source(capture)?;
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
        self.image_recipe_from_source(
            photo,
            SourceRecipe::capture(binding, None),
            reference,
            orientation,
        )
    }

    pub fn image_recipe_from_source(
        &self,
        photo: &Photo,
        mut source: SourceRecipe,
        reference: Option<ReferenceExposure>,
        orientation: Option<Orientation>,
    ) -> Result<ImageRecipe, Error> {
        source.require_layout(&photo.source)?;
        source.set_correction(self.input.flat_field().map(|field| field.map.clone()));
        let active_area = source.area();
        photo.repairs.require_area(active_area)?;
        let orientation = crate::project::require_orientation(photo.orientation, orientation)?;
        let reference = photo
            .source
            .starting_ev()
            .map(crate::exposure_reference::ReferenceExposure::Recorded)
            .or(reference);
        Ok(ImageRecipe {
            neutral: NeutralRecipe::new(source, self.input.interpretation(), reference),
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
