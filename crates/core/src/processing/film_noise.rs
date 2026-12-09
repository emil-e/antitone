use crate::Error;

/// Roll-wide controls for noise reduction on a film negative's repaired positive.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct FilmNoiseReduction {
    /// Expected grain size in original source pixels; not a filter radius.
    pub grain_size: f64,
    pub luminance: f64,
    pub chroma: f64,
}

impl Default for FilmNoiseReduction {
    fn default() -> Self {
        Self {
            grain_size: 1.,
            luminance: 0.,
            chroma: 0.,
        }
    }
}

impl FilmNoiseReduction {
    pub const MIN_GRAIN_SIZE: f64 = 0.5;
    pub const MAX_GRAIN_SIZE: f64 = 8.;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn enabled(self) -> bool {
        self.luminance != 0. || self.chroma != 0.
    }

    /// Keep a finite Grain Size while inactive; an active estimate needs a usable size.
    pub fn validate(self) -> Result<(), Error> {
        if !self.grain_size.is_finite()
            || self.enabled()
                && !(Self::MIN_GRAIN_SIZE..=Self::MAX_GRAIN_SIZE).contains(&self.grain_size)
        {
            return Err(Error::InvalidParameter("invalid film grain size"));
        }
        if ![self.luminance, self.chroma]
            .into_iter()
            .all(|amount| (0. ..=1.).contains(&amount))
        {
            return Err(Error::InvalidParameter("invalid noise reduction amount"));
        }
        Ok(())
    }
}
