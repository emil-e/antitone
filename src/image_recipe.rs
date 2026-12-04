//! Captured photographic intent, independent of execution quality and output target.
use crate::{
    Error,
    adjustment_layers::AdjustmentLayerSnapshot,
    dust_repair::Repair,
    flat_field::FlatField,
    geometry::Composition,
    processing::{InputInterpretation, RollSettings},
    project::{Project, Source, SourceId},
};
use std::sync::Arc;

pub(crate) mod quality;

#[derive(Clone, Debug, PartialEq)]
pub struct SourceRecipe {
    pub source: SourceId,
    pub source_development: crate::development_metadata::Development,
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
        let actual = crate::project::SourceDevelopment::from_developed(source)?;
        if self.source_development.resolved()? != &actual {
            return Err(Error::Raw(
                "captured recipe differs from developed source".into(),
            ));
        }
        Ok(())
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
        let registered = self.neutral.source_development.registered();
        std::mem::size_of::<Self>()
            + registered.camera_model.capacity()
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
                    repair.support.retained_bytes()
                        - std::mem::size_of::<crate::dust_repair::SupportMask>()
                })
                .sum::<usize>()
    }
}

impl Project {
    /// Capture accepted intent without acquiring pixels or resolving repairs.
    pub fn image_recipe(&self, id: SourceId) -> Result<ImageRecipe, Error> {
        let reference = self
            .exposure_metadata
            .as_ref()
            .filter(|metadata| metadata.valid())
            .and_then(|metadata| metadata.entries.iter().find(|entry| entry.source == id))
            .map(|entry| entry.reference.clone());
        self.image_recipe_with_reference(self.source(id)?, reference)
    }

    pub fn image_recipe_with_reference(
        &self,
        source: &Source,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
    ) -> Result<ImageRecipe, Error> {
        let origin = source.path.as_path();
        #[cfg(all(feature = "gpu", feature = "raw", feature = "render"))]
        let file = crate::source::FileKey::new(origin);
        #[cfg(all(feature = "gpu", feature = "raw", feature = "render"))]
        let origin = file.path();
        let development = crate::development_metadata::Development::captured(
            source,
            origin,
            crate::project::DevelopmentMode::for_input(self.input),
            self.development_metadata
                .as_ref()
                .unwrap_or(&Default::default()),
        );
        self.image_recipe_with_source(source, development, reference)
    }

    pub fn image_recipe_with_source(
        &self,
        source: &Source,
        development: crate::development_metadata::Development,
        reference: Option<crate::exposure_reference::ReferenceExposure>,
    ) -> Result<ImageRecipe, Error> {
        source
            .repairs
            .validate(source.development.active_area.into())?;
        Ok(ImageRecipe {
            neutral: SourceRecipe {
                source: source.id,
                source_development: development,
                input: self.input.interpretation(),
                reference,
                correction: self.active_flat_field().map(|field| field.map.clone()),
            },
            denoise: self.input.noise_reduction(),
            roll: self.roll,
            grade: source.grade_snapshot()?,
            composition: Composition::with_crop(
                source.development.active_area.into(),
                self.orientation,
                source.orientation,
                source.crop,
            )?,
            grain: self.rendering.grain,
            halation: self.rendering.halation,
            luts: self.rendering.luts(),
            repairs: source
                .repairs
                .repairs()
                .iter()
                .filter(|repair| repair.enabled)
                .cloned()
                .collect(),
        })
    }
}
