//! Noise reduction on the repaired, ungraded positive.

use crate::Error;

#[cfg(all(feature = "gpu", feature = "project"))]
mod operation;
#[cfg(all(feature = "gpu", feature = "project"))]
pub(crate) use operation::apply;

#[cfg(any(test, all(feature = "gpu", feature = "project")))]
pub(crate) const BANDS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct DenoiseSettings {
    /// Centre of the targeted range, in original source pixels.
    pub scale: f64,
    pub luminance: f64,
    pub chroma: f64,
}

impl Default for DenoiseSettings {
    fn default() -> Self {
        Self {
            scale: 4.,
            luminance: 0.,
            chroma: 0.,
        }
    }
}

impl DenoiseSettings {
    pub const MIN_SCALE: f64 = 1.;
    pub const MAX_SCALE: f64 = 32.;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn enabled(self) -> bool {
        self.luminance != 0. || self.chroma != 0.
    }

    /// Scale needs to be usable only when an amount is nonzero.
    pub fn validate(self) -> Result<(), Error> {
        if !self.scale.is_finite()
            || self.enabled() && !(Self::MIN_SCALE..=Self::MAX_SCALE).contains(&self.scale)
        {
            return Err(Error::InvalidParameter("invalid denoise scale"));
        }
        if ![self.luminance, self.chroma]
            .into_iter()
            .all(|amount| (0. ..=1.).contains(&amount))
        {
            return Err(Error::InvalidParameter("invalid denoise amount"));
        }
        Ok(())
    }

    #[cfg(any(test, all(feature = "gpu", feature = "project")))]
    pub(crate) fn weights(self) -> [f32; BANDS] {
        let center = self.scale.log2();
        // Toward the broad end, treat finer texture as well as the target band.
        // Otherwise moving right brings fine speckle back into the sky.
        let broad = 0.8 * smooth_unit((center - 3.) / 2.);
        // Overlapping scale weights retain a smooth response through the octave centers.
        std::array::from_fn(|i| {
            // The 16-pixel band starts above 8 px so fine scales leave broader texture alone.
            let radius = if i == 4 && center < 4. { 1. } else { 1.5 };
            let t = (1. - (center - i as f64).abs() / radius).max(0.);
            let peak = smooth_unit(t);
            let finer_mix = broad * smooth_unit(center - i as f64);
            (peak + (1. - peak) * finer_mix) as f32
        })
    }
}

#[cfg(any(test, all(feature = "gpu", feature = "project")))]
fn smooth_unit(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_moves_emphasis_continuously_in_source_pixels() {
        let weights = |scale| {
            DenoiseSettings {
                scale,
                ..Default::default()
            }
            .weights()
        };
        assert!(weights(1.)[0] > weights(1.)[2]);
        assert!(weights(8.)[3] > weights(8.)[1]);
        assert!(weights(32.)[0] > weights(16.)[0]);
        assert_eq!(weights(8.)[4..], [0., 0.]);
        assert!(weights(DenoiseSettings::MAX_SCALE)[5] > weights(16.)[5]);
        let middle = weights(2_f64.sqrt());
        assert_eq!(middle[0], middle[1]);
        for knot in [2., 4., 8., 16.] {
            let left = weights(knot - 0.001);
            let right = weights(knot + 0.001);
            assert!(
                left.into_iter()
                    .zip(right)
                    .all(|(a, b)| (a - b).abs() < 0.002)
            );
        }
    }
}
