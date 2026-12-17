use super::finite_or_zero;
use crate::Error;

/// Roll-wide controls for noise reduction on a film negative's repaired positive.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct FilmNoiseReduction {
    /// Multiplier for the grain spectrum and analysis neighbourhood.
    pub scale: f64,
    #[cfg_attr(feature = "project", serde(with = "crate::project::zero_number"))]
    pub luminance: f64,
    #[cfg_attr(feature = "project", serde(with = "crate::project::zero_number"))]
    pub chroma: f64,
}

impl Default for FilmNoiseReduction {
    fn default() -> Self {
        Self {
            scale: 1.,
            luminance: 0.,
            chroma: 0.,
        }
    }
}

impl FilmNoiseReduction {
    pub const MIN_SCALE: f64 = 0.25;
    pub const MAX_SCALE: f64 = 4.;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn enabled(self) -> bool {
        finite_or_zero(self.luminance) > 0. || finite_or_zero(self.chroma) > 0.
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn amounts(self) -> [f32; 2] {
        [self.luminance, self.chroma].map(|value| finite_or_zero(value).clamp(0., 1.) as f32)
    }

    /// Keep a finite scale while inactive; an active estimate needs a usable scale.
    pub fn validate(self) -> Result<(), Error> {
        if !self.scale.is_finite()
            || self.enabled() && !(Self::MIN_SCALE..=Self::MAX_SCALE).contains(&self.scale)
        {
            return Err(Error::InvalidParameter(
                "invalid film noise reduction scale",
            ));
        }
        Ok(())
    }
}
