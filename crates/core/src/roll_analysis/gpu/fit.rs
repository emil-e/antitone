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
use rayon::prelude::*;

mod baseline;
mod picture_base;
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
    if cancelled() {
        return Ok(None);
    }
    let support = SamplingEligibility::new(active, areas, regions)?;
    let rebate = if support.can_supply_rebate() {
        let Some(samples) = sampler.sample_rebate(active, |f| support.rebate(f), cancelled)? else {
            return Ok(None);
        };
        samples
    } else {
        Default::default()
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

/// Retain the spatial grid and support for picture-shadow measurements.
pub struct InversionFrame<'a> {
    pub grid: &'a AnalysisInput,
    pub areas: &'a Areas,
    pub regions: Option<&'a SourceRegions>,
    pub measurements: &'a FrameMeasurements,
}

/// Evidence used for the roll's low-density anchor before shadow protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseSource {
    Rebate,
    PictureShadows,
}

/// The cancellation check can run concurrently while measuring picture shadows.
pub fn fit_inversion(
    frames: &[InversionFrame<'_>],
    interpretation: InputInterpretation,
    field: Option<&FlatField>,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<Option<(NegativeInput, BaseSource)>, Error> {
    let samples = supported_frames(frames.iter().map(|frame| FrameSamples {
        camera_to_ap1: frame.measurements.camera_to_ap1,
        picture: &frame.measurements.picture,
    }))?;
    let rebate = frames.iter().flat_map(|frame| &frame.measurements.rebate);
    let (film_base, source) = if let Some(base) = shadows::rebate_reference(rebate) {
        (base, BaseSource::Rebate)
    } else {
        let contributors = frames
            .iter()
            .zip(&samples)
            .filter_map(|(frame, sample)| (!sample.picture.is_empty()).then_some(frame));
        let Some(base) = picture_base::estimate(contributors, field, cancelled)? else {
            return Ok(None);
        };
        (base, BaseSource::PictureShadows)
    };
    let Some(negative) =
        roll_analysis::estimate_anchors(&samples, interpretation, film_base, &mut || cancelled())?
    else {
        return Ok(None);
    };
    Ok(guard_shadows(frames, field, negative, cancelled)?.map(|negative| (negative, source)))
}

fn guard_shadows(
    frames: &[InversionFrame<'_>],
    field: Option<&FlatField>,
    mut negative: NegativeInput,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<Option<NegativeInput>, Error> {
    // All frames test the same unguarded inversion. Collect in source order so
    // worker completion order cannot decide which error or cancellation wins.
    let measure = |frame: &InversionFrame<'_>| {
        if cancelled() {
            return Ok(None);
        }
        if frame.areas.picture.is_none() {
            return Ok(Some(1.));
        }
        let support = SamplingEligibility::new(frame.grid.area(), frame.areas, frame.regions)?;
        shadows::frame_scale(
            frame.grid,
            frame.measurements.camera_to_ap1,
            field,
            &support,
            negative,
            cancelled,
        )
    };
    let scales: Vec<_> = frames.par_iter().map(measure).collect();
    let mut scale = 1.;
    for result in scales {
        let Some(frame_scale) = result? else {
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
    use crate::{
        coverage::Coverage,
        processing::Calibration,
        project::SourceId,
        scan::DevelopedSource,
        source::{Development, DevelopmentWhiteBalance, UNITY_WB},
        spatial_metadata::{Boundary, Input, Region},
    };
    use std::{path::PathBuf, sync::Arc};

    fn review_fixture() -> (Arc<DevelopedSource>, SourceRegions, Areas) {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw/roll-0.dng");
        let scan = DevelopedSource::open_fixture(&path, Some(UNITY_WB)).unwrap();
        let mut regions = SourceRegions {
            input: Input {
                source: SourceId(1),
                source_path: path,
                development: Development::from_developed(&scan, DevelopmentWhiteBalance::Unity)
                    .unwrap(),
                correction: None,
            },
            picture: Some(Region {
                angle: 0.,
                skew: 0.,
                boundaries: [
                    Boundary::Unknown,
                    Boundary::Unknown,
                    Boundary::Measured {
                        plane: [0., 1., 96.],
                    },
                    Boundary::Unknown,
                ],
            }),
            film: None,
            observation: None,
            holder_opening: None,
            sampling: Default::default(),
            material: None,
        };
        // At this source size the two-pixel safety band leaves only y=8.
        // The first row in the ordinary 90×91 strata is y=10.
        regions.sampling.film_support = Some(
            serde_json::from_value(serde_json::json!({
                "size": [16, 496],
                "cells": "C".repeat(16 * 3) + &"A".repeat(16 * 493),
            }))
            .unwrap(),
        );
        let mut areas = Areas::default();
        areas.edit_picture(Coverage::rectangle([96, 96, 320, 320].into()));

        (scan, regions, areas)
    }

    #[test]
    fn editing_the_picture_replaces_inferred_but_not_measured_picture_edges() {
        let (scan, mut regions, areas) = review_fixture();
        let area = scan.area();
        regions.picture.as_mut().unwrap().boundaries[0] = Boundary::Inferred {
            plane: [1., 0., 160.],
        };
        let site = Rect::from([128, 128, 1, 1]);
        let edited = SamplingEligibility::new(area, &areas, Some(&regions)).unwrap();
        assert!(edited.picture(site));
        let automatic = Areas {
            picture_edited: false,
            ..areas.clone()
        };
        let automatic = SamplingEligibility::new(area, &automatic, Some(&regions)).unwrap();
        assert!(!automatic.picture(site));
        regions.picture.as_mut().unwrap().boundaries[0] = Boundary::Measured {
            plane: [1., 0., 160.],
        };
        let measured = SamplingEligibility::new(area, &areas, Some(&regions)).unwrap();
        assert!(!measured.picture(site));
    }

    #[test]
    fn one_clear_rebate_row_between_strata_can_supply_the_measured_base() {
        let (scan, regions, areas) = review_fixture();
        let area = scan.area();
        let grid = Arc::new(AnalysisInput::capture(&scan, || false).unwrap().unwrap());
        assert_eq!(grid.size(), [496, 496]);

        let (_device, queue, renderer) = crate::photographic::test_support::render_context();
        let sampler =
            CameraSampler::retained(renderer.evaluation(), &queue, grid.clone(), None).unwrap();
        let measurements = sample_frame(
            &sampler,
            area,
            scan.camera_to_ap1(),
            &areas,
            Some(&regions),
            &|| false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(measurements.rebate.len(), 496);

        let frame = InversionFrame {
            grid: &grid,
            areas: &areas,
            regions: Some(&regions),
            measurements: &measurements,
        };
        let input = NegativeInput::from(Calibration { dmin: DVec3::ONE });
        let fit = |frames: &[InversionFrame<'_>]| {
            fit_inversion(frames, input.into(), None, &|| false)
                .unwrap()
                .unwrap()
        };
        let (negative, source) = fit(std::slice::from_ref(&frame));
        assert_eq!(source, BaseSource::Rebate);
        // Every sample in the authored clear plateau is 3000 codes above black.
        let expected = DVec3::splat(3000. / 4031.);
        assert!((negative.calibration.dmin - expected).abs().max_element() < 1. / 65535.);

        // A thin strip still contributes when another frame has enough
        // samples by itself. Each original site votes once in the pooled median.
        let peer = FrameMeasurements {
            camera_to_ap1: scan.camera_to_ap1(),
            rebate: vec![expected * 1.1; 80],
            picture: vec![],
        };
        let other = InversionFrame {
            measurements: &peer,
            ..frame
        };
        let (negative, _) = fit(&[frame, other]);
        assert!((negative.calibration.dmin - expected).abs().max_element() < 1. / 65535.);
    }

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
