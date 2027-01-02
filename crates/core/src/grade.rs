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
    #[cfg_attr(
        feature = "project",
        serde(default, skip_serializing_if = "DynamicRange::is_neutral")
    )]
    pub dynamic_range: DynamicRange,
    pub contrast: ContrastSettings,
    pub saturation: SaturationSettings,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct ContrastSettings {
    pub amount: f64,
    pub pivot: f64,
    /// Signed strengths after Contrast: positive brightens, negative darkens.
    #[cfg_attr(feature = "project", serde(default, skip_serializing_if = "zero_bend"))]
    pub toe: f64,
    #[cfg_attr(feature = "project", serde(default, skip_serializing_if = "zero_bend"))]
    pub shoulder: f64,
    pub preserve_colour: f64,
}

#[cfg(feature = "project")]
fn zero_bend(value: &f64) -> bool {
    *value == 0.
}

impl ContrastSettings {
    pub const BEND_RANGE: std::ops::RangeInclusive<f64> = -1.0..=1.0;

    pub(crate) fn is_identity(self) -> bool {
        self.amount == 1. && self.toe == 0. && self.shoulder == 0.
    }
}

impl Default for ContrastSettings {
    fn default() -> Self {
        Self {
            amount: 1.,
            pivot: 0.18,
            toe: 0.,
            shoulder: 0.,
            preserve_colour: 0.,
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
        self.dynamic_range.hash(state);
        for value in [
            self.exposure,
            self.contrast.amount,
            self.contrast.pivot,
            self.contrast.toe,
            self.contrast.shoulder,
            self.contrast.preserve_colour,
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

    /// Pivot and Preserve are authored settings even at neutral contrast.
    pub(crate) fn is_identity(self) -> bool {
        self.exposure == 0.
            && self.wb == Balance::default()
            && self.dynamic_range.is_neutral()
            && self.contrast.is_identity()
            && self.saturation == SaturationSettings::default()
    }
}

/// Unitless strengths for spatial exposure compensation.
/// Positive values brighten the selected regions; negative values darken them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct DynamicRange {
    pub shadows: f64,
    pub highlights: f64,
}

impl DynamicRange {
    pub const STRENGTH_RANGE: std::ops::RangeInclusive<f64> = -1.0..=1.0;

    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }
}

impl std::hash::Hash for DynamicRange {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        crate::float_hash::f64(self.shadows, state);
        crate::float_hash::f64(self.highlights, state);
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
