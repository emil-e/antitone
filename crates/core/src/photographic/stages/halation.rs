//! Constant-field-preserving, threshold-free redistribution of positive AP1 light.
use crate::{Error, processing_support::Support};
#[cfg(feature = "gpu")]
mod operation;
mod settings;
pub use settings::*;

/// AP1 colour balance for the shared core and tail.
pub const CHANNEL_RATIO: [f64; 3] = [1., 0.56, 0.];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalationParameters {
    /// Core sigma in original-source pixels, resolved from the accepted crop.
    pub sigma: f64,
    /// Unnormalized red coefficient k; the redistributed fraction is k / (1 + k).
    pub strength: f64,
}

impl std::hash::Hash for HalationParameters {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for value in [self.sigma, self.strength] {
            crate::float_hash::f64(value, state);
        }
    }
}

impl HalationParameters {
    pub fn validate(self) -> Result<(), Error> {
        if !self.sigma.is_finite()
            || self.sigma <= 0.
            || !self.strength.is_finite()
            || self.strength < 0.
        {
            return Err(Error::InvalidParameter("invalid halation parameters"));
        }
        Ok(())
    }

    // The 35 mm reference pairs a 26.16 µm core with a 150 µm tail.
    // Keep that ratio through format presets and manual Core size edits.
    fn tail_sigma(self) -> f64 {
        self.sigma * (150. / 26.16)
    }

    pub fn fractions(self) -> [f64; 3] {
        CHANNEL_RATIO.map(|ratio| {
            let k = self.strength * ratio;
            k / (1. + k)
        })
    }

    pub fn support(self, pitch: [f64; 2]) -> Support {
        if self.strength == 0. {
            Support::NONE
        } else {
            Support(crate::gaussian::support(self.tail_sigma(), pitch))
        }
    }
}

#[cfg(all(
    test,
    target_os = "macos",
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render",
    feature = "ocio-reference"
))]
mod export_tests;

#[cfg(test)]
pub(crate) mod reference;
#[cfg(test)]
mod tests;
