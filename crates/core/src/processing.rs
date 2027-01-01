use glam::{DMat3, DVec3};

use crate::Error;
use crate::color::Balance;
use crate::flat_field::FlatFieldSettings;
use crate::geometry::Orientation;

pub(crate) mod characteristic;
pub(crate) mod film_basis;
mod film_noise;
mod negative;
pub use crate::photographic::stages::{
    grading::BaselineTransform,
    interpretation::{InputPipeline, InvertedPixel, corrected_densities, gamma_pivot_wb},
};
pub use characteristic::{BW_GAMMA, DEFAULT_GAMMA, DEFAULT_TOE};
pub use film_noise::FilmNoiseReduction;
pub use negative::{
    CaptureSetup, Characteristic, FilmInterpretation, Material, Negative, NegativeInput,
    NegativeKind,
};

pub const MIN_GAMMA: f64 = 0.1;
pub const MAX_GAMMA: f64 = 3.0;
pub const MAX_EXPOSURE: f64 = 16.0;
pub const MIN_TOE: f64 = 1.0;
pub const MAX_TOE: f64 = 4.0;
pub const MAX_SHOULDER: f64 = 0.02;

/// What a stage can offer the editor. Negative inputs use the film tools; the
/// interpretation controls differ per stage. UI reads this instead of matching variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputCapabilities {
    /// Roll analysis (film-scale fitting) is meaningful.
    pub roll_analysis: bool,
    /// Film-gate auto-crop is meaningful.
    pub auto_crop: bool,
    /// A flat-field reference can correct the scan.
    pub flat_field: bool,
    /// The film-base reference can be measured by a pick.
    pub calibration: bool,
    /// The negative has independently balanced colour records.
    pub gamma_balance: bool,
    /// Toe/shoulder response applies to interpretation.
    pub response: bool,
    /// Digital film emulation (image MTF, halation later, grain) is available.
    pub grain: bool,
}

/// Film base (Dmin), measured as linear native-camera RGB rather than optical density.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct Calibration {
    pub dmin: DVec3,
}

impl Calibration {
    pub fn validate(self) -> Result<Self, Error> {
        for (channel, light) in self.dmin.to_array().into_iter().enumerate() {
            if !light.is_finite() || light <= 0. {
                return Err(Error::InvalidCalibration {
                    channel,
                    reason: "Dmin must be finite and positive",
                });
            }
        }
        Ok(self)
    }
}

/// Shared film-scan balance, applied to the working positive before photo grading.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct FilmBaseline {
    #[cfg_attr(feature = "project", serde(default))]
    pub wb: Balance,
    #[cfg_attr(feature = "project", serde(with = "crate::project::zero_number"))]
    pub exposure: f64,
}

impl FilmBaseline {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn gain(self) -> f64 {
        finite_or_zero(self.exposure)
            .clamp(-MAX_EXPOSURE, MAX_EXPOSURE)
            .exp2()
    }
}

/// Zero is neutral for a signed adjustment and off for an effect amount.
pub(crate) fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0. }
}

impl std::hash::Hash for FilmBaseline {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.wb.hash(state);
        crate::float_hash::f64(self.exposure, state);
    }
}

/// Single-capture colour basis or the three intensities of an ordered RGB source.
/// Digital resolves its viewing matrix and starting exposure before interpretation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputBasis {
    Capture {
        matrix: DMat3,
        acquisition: crate::capture::acquisition::Acquisition,
    },
    SummedRgb,
}

impl From<DMat3> for InputBasis {
    fn from(matrix: DMat3) -> Self {
        Self::Capture {
            matrix,
            acquisition: Default::default(),
        }
    }
}

impl InputBasis {
    /// Matrix for viewing or Digital, not a sensor profile for RGB sums.
    pub fn matrix(self) -> DMat3 {
        match self {
            Self::Capture { matrix, .. } => matrix,
            Self::SummedRgb => crate::capture::camera_basis::srgb_to_ap1(),
        }
    }
}

/// Interpretation at the photographic boundary, before requiring film base.
#[derive(Debug, Clone, Copy, PartialEq, Hash)]
pub enum InputInterpretation {
    Digital,
    Negative(Negative<Option<Calibration>>),
}

impl InputInterpretation {
    pub fn validate_controls(&self) -> Result<(), Error> {
        match self {
            Self::Negative(negative) => negative.validate_controls(),
            Self::Digital => Ok(()),
        }
    }

    pub fn negative(calibration: Calibration) -> Self {
        NegativeInput::from(calibration).into()
    }

    pub fn calibration(&self) -> Option<Calibration> {
        match self {
            Self::Negative(negative) => negative.calibration,
            Self::Digital => None,
        }
    }

    pub fn negative_input(&self) -> Option<NegativeInput> {
        match *self {
            Self::Negative(negative) => Some(NegativeInput {
                calibration: negative.calibration?,
                characteristic: negative.characteristic,
                kind: negative.kind,
            }),
            Self::Digital => None,
        }
    }

    pub fn is_negative(&self) -> bool {
        matches!(self, Self::Negative(_))
    }

    pub fn is_colour_negative(&self) -> bool {
        matches!(self, Self::Negative(negative) if negative.is_colour())
    }

    pub fn is_black_and_white(&self) -> bool {
        matches!(self, Self::Negative(negative) if !negative.is_colour())
    }

    /// Digital starts at the capture white. Film calibration refers to unbalanced light.
    #[cfg(any(feature = "raw", feature = "project"))]
    pub(crate) fn camera_matrix(
        &self,
        transforms: &crate::capture::camera_basis::CameraTransforms,
        reference_ev: Option<f64>,
    ) -> Result<DMat3, Error> {
        let basis = match self {
            Self::Negative(_) => transforms.unity,
            Self::Digital => transforms.as_shot.ok_or(Error::UnusableSample(
                "Digital requires an as-shot camera white",
            ))?,
        };
        self.positive_matrix(basis, reference_ev)
    }

    #[cfg(any(feature = "raw", feature = "project"))]
    pub(crate) fn positive_matrix(
        &self,
        matrix: DMat3,
        reference_ev: Option<f64>,
    ) -> Result<DMat3, Error> {
        let gain = if self.is_negative() {
            1.
        } else {
            exposure_multiplier(reference_ev.unwrap_or(0.)).map_err(|_| {
                Error::InvalidParameter("Digital starting exposure is outside the supported range")
            })?
        };
        Ok(matrix * gain)
    }

    /// Whether the stage has everything it needs to produce a positive.
    pub fn ready(&self) -> bool {
        match self {
            Self::Negative(negative) => negative.calibration.is_some(),
            Self::Digital => true,
        }
    }

    /// What the editor may show for this stage.
    pub fn capabilities(&self) -> InputCapabilities {
        match self {
            Self::Negative(negative) => InputCapabilities {
                roll_analysis: true,
                auto_crop: true,
                flat_field: true,
                calibration: true,
                gamma_balance: negative.is_colour(),
                response: true,
                grain: false,
            },
            Self::Digital => InputCapabilities {
                roll_analysis: false,
                auto_crop: false,
                flat_field: false,
                calibration: false,
                gamma_balance: false,
                response: false,
                grain: true,
            },
        }
    }

    /// The interpretation gamma (Digital is already a positive: no gamma).
    pub fn gamma(&self) -> f64 {
        match self {
            Self::Negative(negative) => negative.characteristic.gamma,
            Self::Digital => DEFAULT_GAMMA,
        }
    }

    /// Per-channel gamma balance (neutral for Digital).
    pub fn gamma_balance(&self) -> Balance {
        match self {
            Self::Negative(negative) => negative.gamma_balance(),
            Self::Digital => Balance::default(),
        }
    }

    /// The same input stage over a source-refined calibration (Digital ignores it).
    pub fn with_calibration(&self, calibration: Calibration) -> Self {
        let mut input = *self;
        if let Self::Negative(negative) = &mut input {
            negative.calibration = Some(calibration);
        }
        input
    }
}

impl From<Calibration> for InputInterpretation {
    fn from(calibration: Calibration) -> Self {
        Self::negative(calibration)
    }
}

impl From<NegativeInput> for InputInterpretation {
    fn from(negative: NegativeInput) -> Self {
        Self::Negative(Negative {
            calibration: Some(negative.calibration),
            characteristic: negative.characteristic,
            kind: negative.kind,
        })
    }
}

impl From<&InputInterpretation> for InputInterpretation {
    fn from(input: &InputInterpretation) -> Self {
        *input
    }
}

impl Default for InputInterpretation {
    fn default() -> Self {
        Self::Negative(FilmInterpretation::default().captured(CaptureSetup::default()))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct ScanSettings {
    pub capture_setup: CaptureSetup,
    #[cfg_attr(
        feature = "project",
        serde(default, skip_serializing_if = "Orientation::is_identity")
    )]
    pub orientation: Orientation,
    #[cfg_attr(
        feature = "project",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub flat_field: Option<FlatFieldSettings>,
}

/// Accepted input mode and settings. Inactive Film controls survive a material switch.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "project",
    serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum InputSettings {
    // An empty record makes Serde reject extra keys on this internally tagged variant.
    Digital {},
    Film {
        interpretation: FilmInterpretation,
        #[cfg_attr(
            feature = "project",
            serde(default, skip_serializing_if = "FilmBaseline::is_default")
        )]
        baseline: FilmBaseline,
        scan: ScanSettings,
        #[cfg_attr(
            feature = "project",
            serde(default, skip_serializing_if = "FilmNoiseReduction::is_default")
        )]
        noise_reduction: FilmNoiseReduction,
    },
}

impl InputSettings {
    pub fn film(interpretation: FilmInterpretation) -> Self {
        Self::Film {
            interpretation,
            baseline: FilmBaseline::default(),
            scan: ScanSettings::default(),
            noise_reduction: FilmNoiseReduction::default(),
        }
    }

    /// The pre-photo baseline is neutral for Digital and exposure-only for B&W.
    pub fn film_baseline(&self) -> FilmBaseline {
        match self {
            Self::Film { baseline, .. } if self.is_black_and_white() => FilmBaseline {
                exposure: baseline.exposure,
                ..Default::default()
            },
            Self::Film { baseline, .. } => *baseline,
            Self::Digital {} => FilmBaseline::default(),
        }
    }

    pub fn film_baseline_mut(&mut self) -> Option<&mut FilmBaseline> {
        match self {
            Self::Film { baseline, .. } => Some(baseline),
            Self::Digital {} => None,
        }
    }

    pub fn scan(&self) -> Option<&ScanSettings> {
        match self {
            Self::Film { scan, .. } => Some(scan),
            Self::Digital {} => None,
        }
    }

    pub fn scan_mut(&mut self) -> Option<&mut ScanSettings> {
        match self {
            Self::Film { scan, .. } => Some(scan),
            Self::Digital {} => None,
        }
    }

    pub fn capture_setup(&self) -> Option<CaptureSetup> {
        self.scan().map(|scan| scan.capture_setup)
    }

    pub fn scan_orientation(&self) -> Orientation {
        self.scan().map(|scan| scan.orientation).unwrap_or_default()
    }

    pub fn scan_orientation_mut(&mut self) -> Option<&mut Orientation> {
        Some(&mut self.scan_mut()?.orientation)
    }

    pub fn flat_field(&self) -> Option<&FlatFieldSettings> {
        self.scan()?.flat_field.as_ref()
    }

    pub fn flat_field_mut(&mut self) -> Option<&mut Option<FlatFieldSettings>> {
        Some(&mut self.scan_mut()?.flat_field)
    }

    pub fn interpretation(&self) -> InputInterpretation {
        match self {
            Self::Digital {} => InputInterpretation::Digital,
            Self::Film {
                interpretation,
                scan,
                ..
            } => InputInterpretation::Negative(interpretation.captured(scan.capture_setup)),
        }
    }

    pub fn set_material(&mut self, choice: Material) {
        let Some(FilmInterpretation::Negative {
            material,
            characteristic,
            ..
        }) = self.film_interpretation_mut()
        else {
            return;
        };
        if material.is_colour() != choice.is_colour() {
            *material = if choice.is_colour() {
                Material::default()
            } else {
                Material::BlackAndWhite {}
            };
            *characteristic = material.default_characteristic();
        }
    }

    pub fn is_colour_negative(&self) -> bool {
        self.interpretation().is_colour_negative()
    }

    pub fn is_black_and_white(&self) -> bool {
        self.interpretation().is_black_and_white()
    }

    pub fn film_interpretation_mut(&mut self) -> Option<&mut FilmInterpretation> {
        match self {
            Self::Film { interpretation, .. } => Some(interpretation),
            Self::Digital {} => None,
        }
    }

    pub fn noise_reduction(&self) -> Option<FilmNoiseReduction> {
        let Self::Film {
            noise_reduction, ..
        } = self
        else {
            return None;
        };
        let mut settings = *noise_reduction;
        if self.is_black_and_white() {
            settings.chroma = 0.;
        }
        Some(settings)
    }

    pub fn validate_controls(&self) -> Result<(), Error> {
        if let Self::Film {
            scan,
            noise_reduction,
            ..
        } = self
        {
            scan.capture_setup.validate()?;
            noise_reduction.validate()?;
        }
        self.interpretation().validate_controls()
    }

    /// Whether leaving the input mode would discard user-editable settings.
    pub fn has_stage_settings(&self) -> bool {
        self.is_negative() && *self != Self::default()
    }

    pub fn negative(calibration: Calibration) -> Self {
        NegativeInput::from(calibration).into()
    }

    pub fn calibration(&self) -> Option<Calibration> {
        self.interpretation().calibration()
    }

    pub fn negative_input(&self) -> Option<NegativeInput> {
        self.interpretation().negative_input()
    }

    pub fn is_negative(&self) -> bool {
        self.interpretation().is_negative()
    }

    pub fn ready(&self) -> bool {
        self.interpretation().ready()
    }

    pub fn capabilities(&self) -> InputCapabilities {
        self.interpretation().capabilities()
    }

    pub fn gamma(&self) -> f64 {
        self.interpretation().gamma()
    }

    pub fn gamma_balance(&self) -> Balance {
        self.interpretation().gamma_balance()
    }

    #[cfg(all(test, any(feature = "raw", feature = "project")))]
    pub(crate) fn positive_matrix(
        &self,
        matrix: DMat3,
        reference_ev: Option<f64>,
    ) -> Result<DMat3, Error> {
        self.interpretation().positive_matrix(matrix, reference_ev)
    }

    pub fn with_calibration(&self, calibration: Calibration) -> Self {
        let mut input = self.clone();
        if let Some(FilmInterpretation::Negative { dmin, .. }) = input.film_interpretation_mut() {
            *dmin = Some(calibration.dmin);
        }
        input
    }
}

impl From<Calibration> for InputSettings {
    fn from(calibration: Calibration) -> Self {
        Self::negative(calibration)
    }
}

impl From<NegativeInput> for InputSettings {
    fn from(negative: NegativeInput) -> Self {
        let (material, capture_setup) = match negative.kind {
            NegativeKind::Colour {
                gamma_balance,
                capture_setup,
            } => (Material::Colour { gamma_balance }, capture_setup),
            NegativeKind::BlackAndWhite => (Material::BlackAndWhite {}, CaptureSetup::default()),
        };
        Self::Film {
            interpretation: FilmInterpretation::Negative {
                dmin: Some(negative.calibration.dmin),
                characteristic: negative.characteristic,
                material,
            },
            scan: ScanSettings {
                capture_setup,
                ..Default::default()
            },
            baseline: FilmBaseline::default(),
            noise_reduction: FilmNoiseReduction::default(),
        }
    }
}

impl From<InputSettings> for InputInterpretation {
    fn from(input: InputSettings) -> Self {
        input.interpretation()
    }
}

impl From<&InputSettings> for InputInterpretation {
    fn from(input: &InputSettings) -> Self {
        input.interpretation()
    }
}

impl From<&InputSettings> for InputSettings {
    fn from(input: &InputSettings) -> Self {
        input.clone()
    }
}

impl Default for InputSettings {
    fn default() -> Self {
        Self::film(FilmInterpretation::default())
    }
}

pub fn exposure_multiplier(stops: f64) -> Result<f64, Error> {
    if !stops.is_finite() || stops.abs() > MAX_EXPOSURE {
        return Err(Error::InvalidParameter(
            "exposure must be within -16..16 stops",
        ));
    }
    Ok(stops.exp2())
}

/// Scalar composition through Baseline grading, without adjustment layers.
#[derive(Debug, Clone)]
pub struct Pipeline {
    input: InputPipeline,
    baseline: BaselineTransform,
}

impl Pipeline {
    pub fn new(
        input: impl Into<InputInterpretation>,
        baseline: FilmBaseline,
        basis: impl Into<InputBasis>,
    ) -> Result<Self, Error> {
        Ok(Self {
            input: InputPipeline::new(input, basis)?,
            baseline: BaselineTransform::new(baseline),
        })
    }

    pub fn apply(&self, camera: DVec3) -> Result<InvertedPixel, Error> {
        self.apply_baseline(self.input.apply(camera)?)
    }

    pub fn apply_baseline(&self, mut positive: InvertedPixel) -> Result<InvertedPixel, Error> {
        positive.rgb = self.baseline.apply(positive.rgb)?;
        Ok(positive)
    }
}
