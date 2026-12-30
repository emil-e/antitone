//! Photographic controls shared by individual adjustments and the project.
use crate::{
    Error,
    adjustment_layers::AdjustmentLayer,
    color::{Balance, wb_matrix},
    photographic::stages::grading::Grade,
    processing::exposure_multiplier,
};

#[derive(Debug, Default, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct GradeSettings {
    pub exposure: f64,
    pub wb: Balance,
    pub tone: ToneSettings,
    pub saturation: SaturationSettings,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct ToneSettings {
    pub contrast: f64,
    pub pivot: f64,
    pub preserve_colour: f64,
    pub shadows: f64,
    pub highlights: f64,
}

impl Default for ToneSettings {
    fn default() -> Self {
        Self {
            contrast: 1.,
            pivot: 0.18,
            preserve_colour: 0.,
            shadows: 0.,
            highlights: 0.,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct SaturationSettings {
    pub amount: f64,
    pub vibrance: f64,
}

impl Default for SaturationSettings {
    fn default() -> Self {
        Self {
            amount: 1.,
            vibrance: 0.,
        }
    }
}

impl std::hash::Hash for GradeSettings {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.wb.hash(state);
        for value in [
            self.exposure,
            self.tone.contrast,
            self.tone.pivot,
            self.tone.preserve_colour,
            self.tone.shadows,
            self.tone.highlights,
            self.saturation.amount,
            self.saturation.vibrance,
        ] {
            crate::float_hash::f64(value, state);
        }
    }
}

impl GradeSettings {
    pub fn validate(self) -> Result<Self, Error> {
        exposure_multiplier(self.exposure)?;
        wb_matrix(self.wb)?;
        Grade::new(self)?;
        Ok(self)
    }

    #[cfg(feature = "project")]
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Pivot and Preserve are authored settings even when there is no tone change.
    pub(crate) fn is_identity(self) -> bool {
        self.exposure == 0.
            && self.wb == Balance::default()
            && self.tone.contrast == 1.
            && self.tone.shadows == 0.
            && self.tone.highlights == 0.
            && self.saturation == SaturationSettings::default()
    }
}

/// Photographic intent after the input baseline, independent of layer names and IDs.
#[derive(Debug, Clone, PartialEq, Hash)]
pub struct GradingSnapshot {
    layers: Vec<AdjustmentLayer>,
    project: GradeSettings,
}

impl GradingSnapshot {
    /// A photo-only grade, also used to evaluate a prefix for a measurement.
    pub fn new(layers: Vec<AdjustmentLayer>) -> Result<Self, Error> {
        for layer in &layers {
            layer.validate()?;
        }
        Ok(Self::from_accepted(layers))
    }

    /// The project layer collection has already validated each adjustment.
    pub(crate) fn from_accepted(layers: Vec<AdjustmentLayer>) -> Self {
        Self {
            layers,
            project: GradeSettings::default(),
        }
    }

    pub fn with_project_grade(mut self, grade: GradeSettings) -> Result<Self, Error> {
        self.project = grade.validate()?;
        Ok(self)
    }

    /// The input to a Photo layer excludes that layer, those above it and the Project grade.
    pub fn before_layer(mut self, index: usize) -> Self {
        self.layers.truncate(index);
        Self::from_accepted(self.layers)
    }

    pub fn layers(&self) -> &[AdjustmentLayer] {
        &self.layers
    }

    pub(crate) fn active_adjustments(&self) -> impl Iterator<Item = AdjustmentLayer> + '_ {
        self.layers()
            .iter()
            .copied()
            .chain([AdjustmentLayer::global(self.project)])
            .filter(|layer| layer.is_active())
    }
}
