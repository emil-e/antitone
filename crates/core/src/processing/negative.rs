use std::hash::{Hash, Hasher};

use glam::DVec3;

use super::{
    Calibration, MAX_GAMMA, MAX_SHOULDER, MAX_TOE, MIN_GAMMA, MIN_TOE, characteristic::Reference,
};
use crate::{Error, color::Balance, float_hash};

/// Device and light used for a single scan, independent of photographic white balance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "project",
    serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum CaptureSetup {
    CameraWhite {
        temperature: u16,
    },
    /// A camera exposure with the red, green and blue emitters on together.
    CameraRgb {},
    ScannerWhite {},
    ScannerRgb {},
}

impl Default for CaptureSetup {
    fn default() -> Self {
        Self::CameraWhite {
            temperature: Self::DEFAULT_TEMPERATURE,
        }
    }
}

impl CaptureSetup {
    pub const DEFAULT_TEMPERATURE: u16 = 6500;
    pub const MIN_TEMPERATURE: u16 = 2700;
    pub const MAX_TEMPERATURE: u16 = 11000;

    pub fn validate(self) -> Result<Self, Error> {
        if let Self::CameraWhite { temperature } = self
            && !(Self::MIN_TEMPERATURE..=Self::MAX_TEMPERATURE).contains(&temperature)
        {
            return Err(Error::InvalidParameter(
                "scan light must be within 2700..11000 K",
            ));
        }
        Ok(self)
    }
}

/// Common shape and contrast for every record, independent of relative density balance.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct Characteristic {
    pub gamma: f64,
    pub toe: f64,
    pub shoulder: f64,
}

impl Characteristic {
    pub const fn colour() -> Self {
        Reference::COLOUR.shape
    }

    pub const fn black_and_white() -> Self {
        Reference::BLACK_AND_WHITE.shape
    }

    pub fn validate(self) -> Result<Self, Error> {
        if !(MIN_GAMMA..=MAX_GAMMA).contains(&self.gamma) {
            return Err(Error::InvalidParameter(
                "global gamma must be within 0.1..3",
            ));
        }
        if !(MIN_TOE..=MAX_TOE).contains(&self.toe)
            || !(0.0..=MAX_SHOULDER).contains(&self.shoulder)
        {
            return Err(Error::InvalidParameter(
                "toe must be within 1..4 and shoulder within 0..0.02",
            ));
        }
        Ok(self)
    }
}

impl Default for Characteristic {
    fn default() -> Self {
        Self::colour()
    }
}

impl Hash for Characteristic {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for value in [self.gamma, self.toe, self.shoulder] {
            float_hash::f64(value, state);
        }
    }
}

impl Hash for Calibration {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for value in self.dmin.to_array() {
            float_hash::f64(value, state);
        }
    }
}

/// Authored negative material. Capture setup belongs to the scan instead.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "project",
    serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum Material {
    Colour { gamma_balance: Balance },
    BlackAndWhite {},
}

impl Default for Material {
    fn default() -> Self {
        Self::Colour {
            gamma_balance: Balance::default(),
        }
    }
}

impl Material {
    pub fn is_colour(self) -> bool {
        matches!(self, Self::Colour { .. })
    }

    pub fn default_characteristic(self) -> Characteristic {
        match self {
            Self::Colour { .. } => Characteristic::colour(),
            Self::BlackAndWhite {} => Characteristic::black_and_white(),
        }
    }
}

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
        characteristic: Characteristic,
        material: Material,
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

impl Default for FilmInterpretation {
    fn default() -> Self {
        Self::Negative {
            dmin: None,
            characteristic: Characteristic::colour(),
            material: Material::default(),
        }
    }
}

impl FilmInterpretation {
    pub(super) fn captured(self, capture_setup: CaptureSetup) -> Negative<Option<Calibration>> {
        let Self::Negative {
            dmin,
            characteristic,
            material,
        } = self;
        let kind = match material {
            Material::Colour { gamma_balance } => NegativeKind::Colour {
                capture_setup,
                gamma_balance,
            },
            Material::BlackAndWhite {} => NegativeKind::BlackAndWhite,
        };
        Negative {
            calibration: dmin.map(|dmin| Calibration { dmin }),
            characteristic,
            kind,
        }
    }
}

/// Only settings that affect the interpretation enter a photographic snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Hash)]
pub enum NegativeKind {
    Colour {
        capture_setup: CaptureSetup,
        gamma_balance: Balance,
    },
    BlackAndWhite,
}

impl Default for NegativeKind {
    fn default() -> Self {
        Self::Colour {
            capture_setup: CaptureSetup::default(),
            gamma_balance: Balance::default(),
        }
    }
}

/// Calibration can be missing at capture or inspection, but not during inversion.
#[derive(Debug, Clone, Copy, PartialEq, Hash)]
pub struct Negative<C = Calibration> {
    pub calibration: C,
    pub characteristic: Characteristic,
    pub kind: NegativeKind,
}

pub type NegativeInput = Negative<Calibration>;

impl<C> Negative<C> {
    pub fn capture_setup(&self) -> Option<CaptureSetup> {
        match self.kind {
            NegativeKind::Colour { capture_setup, .. } => Some(capture_setup),
            NegativeKind::BlackAndWhite => None,
        }
    }

    pub fn is_colour(&self) -> bool {
        matches!(self.kind, NegativeKind::Colour { .. })
    }

    pub fn gamma_balance(&self) -> Balance {
        match self.kind {
            NegativeKind::Colour { gamma_balance, .. } => gamma_balance,
            NegativeKind::BlackAndWhite => Balance::default(),
        }
    }

    pub fn set_gamma_balance(&mut self, balance: Balance) {
        if let NegativeKind::Colour { gamma_balance, .. } = &mut self.kind {
            *gamma_balance = balance;
        }
    }

    pub(super) fn validate_controls(&self) -> Result<(), Error> {
        self.characteristic.validate()?;
        if let NegativeKind::Colour {
            capture_setup,
            gamma_balance,
        } = self.kind
        {
            capture_setup.validate()?;
            gamma_balance.offsets()?;
        }
        Ok(())
    }
}

impl From<Calibration> for NegativeInput {
    fn from(calibration: Calibration) -> Self {
        Self {
            calibration,
            characteristic: Characteristic::colour(),
            kind: NegativeKind::default(),
        }
    }
}

impl NegativeInput {
    pub fn black_and_white(calibration: Calibration) -> Self {
        Self {
            calibration,
            characteristic: Characteristic::black_and_white(),
            kind: NegativeKind::BlackAndWhite,
        }
    }

    pub fn validate(self) -> Result<Self, Error> {
        self.calibration.validate()?;
        self.validate_controls()?;
        Ok(self)
    }
}
