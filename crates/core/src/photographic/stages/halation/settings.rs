use super::HalationParameters;
use crate::Error;

// Appearance fit with Medium image MTF, rounded to control precision; not stock calibration.
pub const DEFAULT_SIZE: f64 = 0.109;
pub const DEFAULT_STRENGTH: f64 = 0.54;
pub const MIN_SIZE: f64 = 0.01;
pub const MAX_SIZE: f64 = 0.50;
pub const MAX_STRENGTH: f64 = 1.;

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct HalationSettings {
    pub enabled: bool,
    /// Gaussian sigma as a percentage of the accepted crop's shorter side.
    pub size: f64,
    /// Red coefficient k, not the final redistributed fraction k / (1 + k).
    pub strength: f64,
}
impl Default for HalationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            size: DEFAULT_SIZE,
            strength: DEFAULT_STRENGTH,
        }
    }
}
impl HalationSettings {
    #[cfg(feature = "project")]
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn active(self) -> bool {
        self.enabled && self.strength != 0.
    }

    /// Keep disabled controls finite for persistence, even when no halo uses them.
    pub fn validate(self) -> Result<(), Error> {
        if !self.size.is_finite()
            || !self.strength.is_finite()
            || self.active()
                && (!(MIN_SIZE..=MAX_SIZE).contains(&self.size)
                    || !(0. ..=MAX_STRENGTH).contains(&self.strength))
        {
            return Err(Error::InvalidParameter(
                "halation size or strength outside supported range",
            ));
        }
        Ok(())
    }

    pub fn parameters(self, crop_size: [u32; 2]) -> Result<Option<HalationParameters>, Error> {
        if !self.active() {
            return Ok(None);
        }
        self.validate()?;
        let extent = crop_size[0].min(crop_size[1]);
        if extent == 0 {
            return Err(Error::InvalidParameter(
                "halation requires cropped frame dimensions",
            ));
        }
        Ok(Some(HalationParameters {
            sigma: self.size / 100. * f64::from(extent),
            strength: self.strength,
        }))
    }
}
