use super::finite_or_zero;
use crate::Error;

/// Roll-wide controls for noise reduction on a film negative's repaired positive.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct FilmNoiseReduction {
    /// Project encoding of the operating scale, with 2.0 representing 1×.
    pub grain_size: f64,
    #[cfg_attr(feature = "project", serde(with = "crate::project::zero_number"))]
    pub luminance: f64,
    #[cfg_attr(feature = "project", serde(with = "crate::project::zero_number"))]
    pub chroma: f64,
}

impl Default for FilmNoiseReduction {
    fn default() -> Self {
        Self {
            grain_size: 2.,
            luminance: 0.,
            chroma: 0.,
        }
    }
}

impl FilmNoiseReduction {
    pub const MIN_GRAIN_SIZE: f64 = 0.5;
    pub const MAX_GRAIN_SIZE: f64 = 8.;

    pub fn scale(self) -> f64 {
        self.grain_size / Self::default().grain_size
    }

    pub fn set_scale(&mut self, scale: f64) {
        self.grain_size = scale * Self::default().grain_size;
    }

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
        if !self.grain_size.is_finite()
            || self.enabled()
                && !(Self::MIN_GRAIN_SIZE..=Self::MAX_GRAIN_SIZE).contains(&self.grain_size)
        {
            return Err(Error::InvalidParameter("invalid film grain size"));
        }
        Ok(())
    }
}
