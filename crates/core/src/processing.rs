use glam::{DMat3, DVec3};

use crate::Error;
use crate::color::Balance;
use crate::flat_field::FlatFieldSettings;
use crate::geometry::Orientation;

mod film_noise;
pub(crate) use crate::photographic::stages::interpretation::log_ratio;
pub use crate::photographic::stages::{
    grading::BaselineTransform,
    interpretation::{InputPipeline, Inversion, InvertedPixel},
};
pub use film_noise::FilmNoiseReduction;

pub const DEFAULT_GAMMA: f64 = 0.60;
pub const MIN_GAMMA: f64 = 0.1;
pub const MAX_GAMMA: f64 = 3.0;
pub const MAX_EXPOSURE: f64 = 16.0;
pub const DEFAULT_TOE: f64 = 2.5;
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
    /// Global gamma and per-channel balance apply to interpretation.
    pub gamma_balance: bool,
    /// Toe/shoulder response applies to interpretation.
    pub response: bool,
    /// Digital film emulation (image MTF, halation later, grain) is available.
    pub grain: bool,
}

/// The interpretation curve's toe and shoulder. Toe 1 with no shoulder removes their
/// shaping, leaving gamma to set contrast.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct Response {
    pub toe: f64,
    pub shoulder: f64,
}

impl Response {
    /// The shared film response prior: a default toe and no shoulder.
    pub const fn film() -> Self {
        Self {
            toe: DEFAULT_TOE,
            shoulder: 0.0,
        }
    }

    pub fn shape(self) -> Result<(f64, f64), Error> {
        if !self.toe.is_finite()
            || !(MIN_TOE..=MAX_TOE).contains(&self.toe)
            || !self.shoulder.is_finite()
            || !(0.0..=MAX_SHOULDER).contains(&self.shoulder)
        {
            return Err(Error::InvalidParameter(
                "toe must be within 1..4 and shoulder within 0..0.02",
            ));
        }
        Ok((self.toe, self.shoulder))
    }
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

/// A negative scan's interpretation inputs: measured film base and the response curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NegativeInput {
    pub calibration: Calibration,
    pub response: Response,
    pub gamma: f64,
    pub gamma_balance: Balance,
}

impl From<Calibration> for NegativeInput {
    /// The shared film prior over a measured base (default response, gamma and neutral balance).
    fn from(calibration: Calibration) -> Self {
        Self {
            calibration,
            response: Response::film(),
            gamma: DEFAULT_GAMMA,
            gamma_balance: Balance::default(),
        }
    }
}

impl NegativeInput {
    pub fn channel_gammas(self) -> Result<DVec3, Error> {
        negative_response_controls(self.response, self.gamma, self.gamma_balance)
            .map(|(_, gammas)| gammas)
    }
}

pub(crate) fn negative_response_controls(
    response: Response,
    gamma: f64,
    gamma_balance: Balance,
) -> Result<(Response, DVec3), Error> {
    response.shape()?;
    if !gamma.is_finite() || !(MIN_GAMMA..=MAX_GAMMA).contains(&gamma) {
        return Err(Error::InvalidParameter(
            "global gamma must be within 0.1..3",
        ));
    }
    Ok((response, gamma_balance.offsets()?.exp() * gamma))
}

/// Controls that interpret camera light transmitted through film.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "project",
    serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum FilmInterpretation {
    Negative {
        #[cfg_attr(feature = "project", serde(serialize_with = "serialize_dmin"))]
        dmin: Option<DVec3>,
        response: Response,
        gamma: f64,
        gamma_balance: Balance,
    },
}

#[cfg(feature = "project")]
fn serialize_dmin<S: serde::Serializer>(
    dmin: &Option<DVec3>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::Serialize;

    dmin.filter(|rgb| rgb.is_finite()).serialize(serializer)
}

/// Input to source interpretation, independent of scan processing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputInterpretation {
    Digital,
    Film(FilmInterpretation),
}

impl InputInterpretation {
    /// Validate the response controls independently of film-base availability.
    pub fn validate_controls(&self) -> Result<(), Error> {
        match *self {
            Self::Film(FilmInterpretation::Negative {
                response,
                gamma,
                gamma_balance,
                ..
            }) => negative_response_controls(response, gamma, gamma_balance).map(|_| ()),
            Self::Digital => Ok(()),
        }
    }

    /// A fresh negative interpretation over measured film base, with the shared response prior.
    pub fn negative(calibration: Calibration) -> Self {
        Self::Film(FilmInterpretation::Negative {
            dmin: Some(calibration.dmin),
            response: Response::film(),
            gamma: DEFAULT_GAMMA,
            gamma_balance: Balance::default(),
        })
    }

    pub fn calibration(&self) -> Option<Calibration> {
        match self {
            Self::Film(FilmInterpretation::Negative {
                dmin: Some(dmin), ..
            }) => Some(Calibration { dmin: *dmin }),
            _ => None,
        }
    }

    /// The complete negative interpretation for processing, once calibrated.
    pub fn negative_input(&self) -> Option<NegativeInput> {
        match self {
            Self::Film(FilmInterpretation::Negative {
                response,
                gamma,
                gamma_balance,
                ..
            }) => Some(NegativeInput {
                calibration: self.calibration()?,
                response: *response,
                gamma: *gamma,
                gamma_balance: *gamma_balance,
            }),
            Self::Digital => None,
        }
    }

    pub fn is_negative(&self) -> bool {
        matches!(self, Self::Film(FilmInterpretation::Negative { .. }))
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
            Self::Film(FilmInterpretation::Negative { .. }) => self.calibration().is_some(),
            Self::Digital => true,
        }
    }

    /// What the editor may show for this stage.
    pub fn capabilities(&self) -> InputCapabilities {
        match self {
            Self::Film(FilmInterpretation::Negative { .. }) => InputCapabilities {
                roll_analysis: true,
                auto_crop: true,
                flat_field: true,
                calibration: true,
                gamma_balance: true,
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
            Self::Film(FilmInterpretation::Negative { gamma, .. }) => *gamma,
            Self::Digital => DEFAULT_GAMMA,
        }
    }

    /// Per-channel gamma balance (neutral for Digital).
    pub fn gamma_balance(&self) -> Balance {
        match self {
            Self::Film(FilmInterpretation::Negative { gamma_balance, .. }) => *gamma_balance,
            Self::Digital => Balance::default(),
        }
    }

    /// The same input stage over a source-refined calibration (Digital ignores it).
    pub fn with_calibration(&self, calibration: Calibration) -> Self {
        let mut input = *self;
        if let Self::Film(FilmInterpretation::Negative { dmin, .. }) = &mut input {
            *dmin = Some(calibration.dmin);
        }
        input
    }
}

impl From<Calibration> for InputInterpretation {
    fn from(calibration: Calibration) -> Self {
        Self::negative(calibration)
    }
}

impl From<NegativeInput> for FilmInterpretation {
    fn from(negative: NegativeInput) -> Self {
        Self::Negative {
            dmin: Some(negative.calibration.dmin),
            response: negative.response,
            gamma: negative.gamma,
            gamma_balance: negative.gamma_balance,
        }
    }
}

impl From<NegativeInput> for InputInterpretation {
    fn from(negative: NegativeInput) -> Self {
        Self::Film(negative.into())
    }
}

impl From<&InputInterpretation> for InputInterpretation {
    fn from(input: &InputInterpretation) -> Self {
        *input
    }
}

impl Default for FilmInterpretation {
    fn default() -> Self {
        Self::Negative {
            dmin: None,
            response: Response::film(),
            gamma: DEFAULT_GAMMA,
            gamma_balance: Balance::default(),
        }
    }
}

impl Default for InputInterpretation {
    fn default() -> Self {
        Self::Film(FilmInterpretation::default())
    }
}

/// Accepted input mode and its settings. Film-scan controls do not enter interpretation.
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
        #[cfg_attr(
            feature = "project",
            serde(default, skip_serializing_if = "Orientation::is_identity")
        )]
        scan_orientation: Orientation,
        #[cfg_attr(
            feature = "project",
            serde(default, skip_serializing_if = "FilmNoiseReduction::is_default")
        )]
        noise_reduction: FilmNoiseReduction,
        #[cfg_attr(
            feature = "project",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        flat_field: Option<FlatFieldSettings>,
    },
}

impl InputSettings {
    pub fn film(interpretation: impl Into<FilmInterpretation>) -> Self {
        Self::Film {
            interpretation: interpretation.into(),
            baseline: FilmBaseline::default(),
            scan_orientation: Orientation::default(),
            noise_reduction: FilmNoiseReduction::default(),
            flat_field: None,
        }
    }

    /// The pre-photo baseline is neutral for a Digital input.
    pub fn film_baseline(&self) -> FilmBaseline {
        match self {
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

    /// Digital has no shared transform ahead of the individual photo orientation.
    pub fn scan_orientation(&self) -> Orientation {
        match self {
            Self::Film {
                scan_orientation, ..
            } => *scan_orientation,
            Self::Digital {} => Orientation::default(),
        }
    }

    pub fn scan_orientation_mut(&mut self) -> Option<&mut Orientation> {
        match self {
            Self::Film {
                scan_orientation, ..
            } => Some(scan_orientation),
            Self::Digital {} => None,
        }
    }

    pub fn flat_field(&self) -> Option<&FlatFieldSettings> {
        match self {
            Self::Film { flat_field, .. } => flat_field.as_ref(),
            Self::Digital {} => None,
        }
    }

    /// The correction slot belongs to Film; Digital has no slot to edit.
    pub fn flat_field_mut(&mut self) -> Option<&mut Option<FlatFieldSettings>> {
        match self {
            Self::Film { flat_field, .. } => Some(flat_field),
            Self::Digital {} => None,
        }
    }

    pub fn interpretation(&self) -> InputInterpretation {
        match self {
            Self::Digital {} => InputInterpretation::Digital,
            Self::Film { interpretation, .. } => InputInterpretation::Film(*interpretation),
        }
    }

    pub fn film_interpretation_mut(&mut self) -> Option<&mut FilmInterpretation> {
        match self {
            Self::Film { interpretation, .. } => Some(interpretation),
            Self::Digital {} => None,
        }
    }

    pub fn noise_reduction(&self) -> Option<FilmNoiseReduction> {
        match self {
            Self::Film {
                noise_reduction, ..
            } => Some(*noise_reduction),
            Self::Digital {} => None,
        }
    }

    pub fn validate_controls(&self) -> Result<(), Error> {
        self.interpretation().validate_controls()?;
        if let Some(settings) = self.noise_reduction() {
            settings.validate()?;
        }
        Ok(())
    }

    /// Whether leaving the input mode would discard user-editable settings.
    pub fn has_stage_settings(&self) -> bool {
        match self {
            Self::Film {
                interpretation,
                baseline,
                scan_orientation,
                noise_reduction,
                flat_field,
            } => {
                *interpretation != FilmInterpretation::default()
                    || !baseline.is_default()
                    || !scan_orientation.is_identity()
                    || !noise_reduction.is_default()
                    || flat_field.is_some()
            }
            Self::Digital {} => false,
        }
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
        Self::film(negative)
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
        matrix: DMat3,
    ) -> Result<Self, Error> {
        Ok(Self {
            input: InputPipeline::new(input, matrix)?,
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
