//! One log-chroma centering vote per photograph, at the already fitted gamma.
use super::*;
use crate::color::{ap1_to_cones, opponent_coordinates};
use glam::DVec2;

const WB_SAMPLES_PER_FRAME: usize = 1024;

pub(super) fn estimate(
    positives: &[Vec<DVec3>],
    cancelled: &impl Fn() -> bool,
) -> Result<Option<(Balance, Vec<usize>)>, Error> {
    let ap1_to_cones = ap1_to_cones();
    let white = (ap1_to_cones * DVec3::ONE).ln();
    let mut warmth = Vec::new();
    let mut tint = Vec::new();
    let mut counts = Vec::with_capacity(positives.len());
    let mut chroma = Vec::new();
    for frame in positives {
        if cancelled() {
            return Ok(None);
        }
        chroma.clear();
        for &positive in frame {
            let cones = ap1_to_cones * positive;
            if !cones.is_finite() {
                return Err(Error::NumericalOverflow);
            }
            if cones.min_element() > 0. {
                chroma.push(opponent_coordinates(cones.ln() - white));
            }
        }
        let count = chroma.len().min(WB_SAMPLES_PER_FRAME);
        counts.push(count);
        if count == 0 {
            continue;
        }
        let sum: DVec2 = (0..count).map(|i| centre_sample(&chroma, count, i)).sum();
        // In log-cone opponents, photographic WB adds its two coordinates.
        let correction = -sum / count as f64;
        warmth.push(correction.x);
        tint.push(correction.y);
    }
    if warmth.is_empty() {
        return Err(Error::UnusableSample(
            "no usable picture chroma samples for roll white balance",
        ));
    }

    // Keep the frame votes unbounded; only the installed roll correction uses control limits.
    let wb = Balance {
        warmth: quantile(&mut warmth, 0.5).clamp(-1., 1.),
        tint: quantile(&mut tint, 0.5).clamp(-1., 1.),
    };
    Ok(Some((wb, counts)))
}

#[cfg(test)]
mod tests;
