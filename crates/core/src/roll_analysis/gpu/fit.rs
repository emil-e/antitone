//! Film inversion and baseline fitting from captured source evidence.

use super::CameraSampler;
use crate::{
    Error,
    flat_field::FlatField,
    processing::{InputInterpretation, NegativeInput},
    raw::Rect,
    roll_analysis::{self, FrameSamples, MAX_SAMPLES_PER_FRAME},
    scan::AnalysisInput,
    scan_regions::Areas,
    spatial_metadata::SourceRegions,
};
use glam::{DMat3, DVec3};

mod baseline;
mod sampling_eligibility;
mod shadows;

pub use baseline::{BalanceSource, BaselineEvidence, BaselineFrame, FrameDomain, check_proposal};
pub use sampling_eligibility::{SamplingEligibility, sampling_inset};

/// Resolve the 0.5% picture tail with more than a singleton rank.
pub const MIN_PICTURE_SAMPLES: usize = 512;

/// Choose the largest set that can resolve the dense tail at equal per-frame weight.
/// A small window may contribute alongside peers, but cannot collapse the roll's tail budget.
pub fn picture_sample_floor(counts: impl IntoIterator<Item = usize>) -> Result<usize, Error> {
    let mut counts: Vec<_> = counts.into_iter().filter(|&n| n > 0).collect();
    counts.sort_unstable_by(|a, b| b.cmp(a));
    counts
        .into_iter()
        .enumerate()
        .rfind(|&(i, count)| count >= MIN_PICTURE_SAMPLES.div_ceil(i + 1))
        .map(|(_, count)| count)
        .ok_or(Error::UnusableSample(
            "too few eligible roll picture samples for the dense tail",
        ))
}

/// Keep one slot per frame, withholding undersupported pictures from the fit.
pub fn supported_frames<'a>(
    frames: impl Iterator<Item = FrameSamples<'a>>,
) -> Result<Vec<FrameSamples<'a>>, Error> {
    let mut frames: Vec<_> = frames.collect();
    let picture_floor = picture_sample_floor(frames.iter().map(|frame| frame.picture.len()))?;
    for frame in &mut frames {
        if frame.picture.len() < picture_floor {
            frame.picture = &[];
        }
    }
    Ok(frames)
}

/// Corrected original-site samples admitted by the captured spatial support.
pub struct FrameMeasurements {
    pub camera_to_ap1: DMat3,
    pub rebate: Vec<DVec3>,
    pub picture: Vec<DVec3>,
}

pub fn sample_frame(
    sampler: &CameraSampler<'_>,
    active: Rect,
    camera_to_ap1: DMat3,
    areas: &Areas,
    regions: Option<&SourceRegions>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<FrameMeasurements>, Error> {
    let support = SamplingEligibility::new(active, areas, regions)?;
    let Some(rebate) = sampler.sample(
        active,
        MAX_SAMPLES_PER_FRAME,
        |f| support.rebate(f),
        cancelled,
    )?
    else {
        return Ok(None);
    };
    let picture = if areas.picture.is_none() {
        Vec::new()
    } else {
        let Some(picture) = sampler.sample(
            active,
            MAX_SAMPLES_PER_FRAME,
            |f| support.picture(f),
            cancelled,
        )?
        else {
            return Ok(None);
        };
        picture
    };
    Ok(Some(FrameMeasurements {
        camera_to_ap1,
        rebate,
        picture,
    }))
}

/// Retain the spatial grid and support for the shadow guard, alongside the anchor samples.
pub struct InversionFrame<'a> {
    pub grid: &'a AnalysisInput,
    pub areas: &'a Areas,
    pub regions: Option<&'a SourceRegions>,
    pub measurements: &'a FrameMeasurements,
}

pub fn fit_inversion(
    frames: &[InversionFrame<'_>],
    interpretation: InputInterpretation,
    field: Option<&FlatField>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<NegativeInput>, Error> {
    let samples = supported_frames(frames.iter().map(|frame| FrameSamples {
        camera_to_ap1: frame.measurements.camera_to_ap1,
        picture: &frame.measurements.picture,
    }))?;
    let rebate: Vec<_> = frames
        .iter()
        .flat_map(|frame| frame.measurements.rebate.iter().copied())
        .collect();
    let film_base = shadows::rebate_reference(&rebate).ok_or(Error::UnusableSample(
        "too few clear film rebate samples for Dmin",
    ))?;
    let Some(negative) =
        roll_analysis::estimate_anchors(&samples, interpretation, film_base, &mut || cancelled())?
    else {
        return Ok(None);
    };
    guard_shadows(frames, field, negative, cancelled)
}

fn guard_shadows(
    frames: &[InversionFrame<'_>],
    field: Option<&FlatField>,
    mut negative: NegativeInput,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<NegativeInput>, Error> {
    let mut scale = 1.;
    for frame in frames {
        if cancelled() {
            return Ok(None);
        }
        if frame.areas.picture.is_none() {
            continue;
        }
        let support = SamplingEligibility::new(frame.grid.area(), frame.areas, frame.regions)?;
        let Some(frame_scale) = shadows::frame_scale(
            frame.grid,
            frame.measurements.camera_to_ap1,
            field,
            &support,
            negative,
            cancelled,
        )?
        else {
            return Ok(None);
        };
        scale = f64::max(scale, frame_scale);
    }
    log::debug!(scale; "analysis_shadow_guard");
    negative.calibration.dmin *= scale;
    Ok(Some(negative))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_tail_budget_keeps_peers_that_can_resolve_the_tail_together() {
        assert_eq!(picture_sample_floor([0, 400, 256, 1]).unwrap(), 256);
    }

    #[test]
    fn dense_tail_budget_keeps_a_large_frame_when_smaller_peers_cannot_help() {
        assert_eq!(picture_sample_floor([1024, 100, 0]).unwrap(), 1024);
    }

    #[test]
    fn dense_tail_budget_rejects_insufficient_combined_support() {
        assert!(picture_sample_floor([0, 250, 250]).is_err());
    }
}
