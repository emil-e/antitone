//! Captured photographic intent, independent of execution quality and output target.
use crate::{
    Error,
    adjustment_layers::AdjustmentLayerSnapshot,
    dust_repair::Repair,
    flat_field::FlatField,
    geometry::{Composition, SourceRegion},
    processing::{InputInterpretation, RollSettings},
    project::{Project, Source, SourceId},
};
use std::sync::Arc;

pub(crate) mod quality;

#[derive(Clone, Debug, PartialEq)]
pub struct SourceRecipe {
    pub source: SourceId,
    pub source_development: crate::development_metadata::Capture,
    pub input: InputInterpretation,
    pub reference: Option<crate::exposure_reference::ReferenceExposure>,
    pub correction: Option<Arc<FlatField>>,
}

/// Complete photographic intent. Owners construct a value before sharing its snapshot;
/// graph operations capture their arguments rather than following subsequent edits.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageRecipe {
    pub neutral: SourceRecipe,
    pub denoise: Option<crate::photographic::stages::denoise::DenoiseSettings>,
    pub roll: RollSettings,
    pub grade: AdjustmentLayerSnapshot,
    pub composition: Composition,
    pub grain: crate::photographic::stages::grain::GrainSettings,
    pub halation: crate::photographic::stages::halation::HalationSettings,
    pub luts: crate::looks::LutChain,
    pub repairs: Vec<Repair>,
}

impl SourceRecipe {
    /// Check the acquired camera basis against the recipe's registered development and input.
    #[cfg(feature = "raw")]
    pub fn require_source(&self, source: &crate::scan::DevelopedSource) -> Result<(), Error> {
        source.require_input(&self.input)?;
        self.source_development.observe_native(source)
    }

    pub fn starting_exposure(&self) -> Option<&crate::exposure_reference::ReferenceExposure> {
        if self.input.is_negative() {
            return None;
        }
        let supplied = self.reference.as_ref();
        #[cfg(all(feature = "gpu", feature = "raw"))]
        let supplied = supplied.or_else(|| self.source_development.reference().get());
        supplied
    }

    pub fn processing_transform(&self) -> Result<(InputInterpretation, glam::DMat3), Error> {
        let matrix = self.input.positive_matrix(
            glam::DMat3::from_cols_array_2d(&self.source_development.resolved()?.camera_to_ap1),
            self.starting_exposure().map(|reference| reference.ev()),
        )?;
        Ok((self.input, matrix))
    }
}

impl ImageRecipe {
    pub fn noise_reduction(&self) -> Option<crate::photographic::stages::denoise::DenoiseSettings> {
        self.denoise
    }

    /// Conservative cache charge including referenced correction payload, without deduplicating Arcs.
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self
                .neutral
                .correction
                .as_ref()
                .map_or(0, |field| field.retained_bytes())
            + self.luts.retained_bytes()
            + self.grade.retained_bytes()
            - std::mem::size_of::<AdjustmentLayerSnapshot>()
            + self.repairs.capacity() * std::mem::size_of::<Repair>()
            + self
                .repairs
                .iter()
                .map(|repair| {
                    repair.mask.retained_bytes()
                        - std::mem::size_of::<crate::dust_repair::RepairMask>()
                })
                .sum::<usize>()
    }
}

impl Project {
    /// Capture accepted intent for a project without Film & paper.
    /// For an uninspected photo without a saved orientation, acquire the header and
    /// use `image_recipe_with_source`. Use `image_recipe_in` with prepared materials.
    pub fn image_recipe(
        &self,
        id: SourceId,
        active_area: SourceRegion,
    ) -> Result<ImageRecipe, Error> {
        let source = self.source(id)?;
        let reference = source
            .starting_ev
            .map(crate::exposure_reference::ReferenceExposure::Recorded);
        self.image_recipe_with_reference(source, reference, active_area)
    }

    pub fn image_recipe_with_reference(
        &self,
        source: &Source,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
        active_area: SourceRegion,
    ) -> Result<ImageRecipe, Error> {
        let origin = source.path.as_path();
        #[cfg(all(feature = "gpu", feature = "raw", feature = "render"))]
        let file = crate::source::FileKey::new(origin);
        #[cfg(all(feature = "gpu", feature = "raw", feature = "render"))]
        let origin = file.path();
        let development = crate::development_metadata::Capture::for_source(
            source,
            origin,
            crate::project::DevelopmentWhiteBalance::for_input(&self.input),
            &Default::default(),
        );
        self.image_recipe_without_look(source, development, reference, active_area)
    }

    pub fn image_recipe_with_source(
        &self,
        source: &Source,
        development: crate::development_metadata::Capture,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
    ) -> Result<ImageRecipe, Error> {
        let active_area = development.resolved()?.layout.active_area.into();
        self.image_recipe_without_look(source, development, reference, active_area)
    }

    fn image_recipe_without_look(
        &self,
        source: &Source,
        development: crate::development_metadata::Capture,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
        active_area: SourceRegion,
    ) -> Result<ImageRecipe, Error> {
        if self.rendering.look.is_some() {
            return Err(Error::Rendering(
                "Film & paper must be prepared before recipe capture".into(),
            ));
        }
        self.image_recipe_in(source, development, reference, None, active_area)
    }

    /// Bind accepted edits to the active rectangle used by this consumer.
    pub fn image_recipe_in(
        &self,
        source: &Source,
        development: crate::development_metadata::Capture,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
        film_and_paper: Option<Arc<crate::looks::LookAsset>>,
        active_area: SourceRegion,
    ) -> Result<ImageRecipe, Error> {
        source.repairs.require_area(active_area)?;
        let orientation = development.orientation(source)?;
        Ok(ImageRecipe {
            neutral: SourceRecipe {
                source: source.id,
                source_development: development,
                input: self.input.interpretation(),
                reference,
                correction: self.input.flat_field().map(|field| field.map.clone()),
            },
            denoise: self.input.noise_reduction(),
            roll: self.roll,
            grade: source.grade_snapshot()?,
            composition: Composition::with_crop(
                active_area,
                self.orientation,
                orientation,
                source.crop,
            )?,
            grain: self.rendering.grain,
            halation: self.rendering.halation,
            luts: self.rendering.luts(film_and_paper),
            repairs: source.repairs.repairs().to_vec(),
        })
    }
}
