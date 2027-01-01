//! Film inversion and baseline fitting from captured source evidence.

use super::{CameraSampler, ResponseModel};
use crate::{
    Error, evaluation,
    flat_field::FlatField,
    gpu::submission::Queue,
    photographic::graph::camera_response,
    processing::{Calibration, InputInterpretation, NegativeInput},
    raw::Rect,
    roll_analysis::{self, FittedInversion, FrameSamples, MAX_SAMPLES_PER_FRAME},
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

/// Corrected light and its position on the statistical grid, in raster order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RebateSample {
    pub light: DVec3,
    pub(super) grid: [u32; 2],
}

#[cfg(test)]
fn rebate_row(light: impl IntoIterator<Item = DVec3>) -> Vec<RebateSample> {
    light
        .into_iter()
        .enumerate()
        .map(|(x, light)| RebateSample {
            light,
            grid: [x as u32, 0],
        })
        .collect()
}

/// Corrected original-site samples admitted by the captured spatial support.
pub struct FrameMeasurements {
    pub camera_to_ap1: DMat3,
    pub rebate: Vec<RebateSample>,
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
    evaluation: &evaluation::Context,
    queue: &Queue,
    frames: &[InversionFrame<'_>],
    interpretation: InputInterpretation,
    field: Option<&FlatField>,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<Option<(FittedInversion, BaseSource)>, Error> {
    if cancelled() {
        return Ok(None);
    }
    let samples = supported_frames(frames.iter().map(|frame| FrameSamples {
        camera_to_ap1: frame.measurements.camera_to_ap1,
        picture: &frame.measurements.picture,
    }))?;
    let rebate = frames
        .iter()
        .flat_map(|frame| &frame.measurements.rebate)
        .map(|site| &site.light);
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
    let negative = interpretation
        .with_calibration(Calibration { dmin: film_base })
        .negative_input()
        .ok_or(Error::InvalidParameter(
            "roll analysis requires a negative input",
        ))?
        .validate()?;
    let Some(negative) = guard_shadows(frames, field, negative, source, cancelled)? else {
        return Ok(None);
    };
    let negative = negative.validate()?;
    let Some(illumination) = negative.illumination() else {
        return Ok(Some((FittedInversion::unconstrained(negative), source)));
    };
    let model = ResponseModel::new(evaluation, queue);
    let Some(densities) = model.measure(&samples, cancelled, |camera, matrix| {
        camera_response::corrected_densities(camera, negative.calibration, illumination, matrix)
    })?
    else {
        return Ok(None);
    };
    Ok(
        roll_analysis::anchor_spans::fit_gamma(&densities, negative, cancelled)?
            .map(|fit| (fit, source)),
    )
}

fn guard_shadows(
    frames: &[InversionFrame<'_>],
    field: Option<&FlatField>,
    mut negative: NegativeInput,
    source: BaseSource,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<Option<NegativeInput>, Error> {
    let guard = match source {
        BaseSource::Rebate => {
            let rebates = frames
                .iter()
                .map(|frame| frame.measurements.rebate.as_slice());
            shadows::ShadowGuard::from_rebate(negative, rebates)
        }
        BaseSource::PictureShadows => shadows::ShadowGuard::undiscounted(negative),
    };

    // All frames test the same original base. Collect in source order so
    // worker completion order cannot decide which error or cancellation wins.
    let measure = |frame: &InversionFrame<'_>| {
        if cancelled() {
            return Ok(None);
        }
        if frame.areas.picture.is_none() {
            return Ok(Some(1.));
        }
        let support = SamplingEligibility::new(frame.grid.area(), frame.areas, frame.regions)?;
        shadows::frame_scale(frame.grid, field, &support, &guard, cancelled)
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
        project::PhotoId,
        scan::LoadedCapture,
        spatial_metadata::{Boundary, Input, Region},
    };
    use std::{path::PathBuf, sync::Arc};

    fn review_fixture() -> (Arc<LoadedCapture>, SourceRegions, Areas) {
        let path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw/roll-0.dng");
        let scan = LoadedCapture::open(&path).unwrap();
        let mut regions = SourceRegions {
            input: Input {
                photo: PhotoId(1),
                source: crate::source_recipe::Inputs::Capture(path),
                area: scan.info().area,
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
        let (_device, queue, renderer) = crate::photographic::test_support::render_context();
        let grid = Arc::new(
            AnalysisInput::capture(&scan, renderer.evaluation(), &queue, || false)
                .unwrap()
                .unwrap(),
        );
        assert_eq!(grid.size(), [496, 496]);

        let sampler =
            CameraSampler::retained(renderer.evaluation(), &queue, grid.clone(), None).unwrap();
        let measurements = sample_frame(
            &sampler,
            area,
            scan.info().transforms.unity,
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
            fit_inversion(
                renderer.evaluation(),
                &queue,
                frames,
                input.into(),
                None,
                &|| false,
            )
            .unwrap()
            .unwrap()
        };
        let (fit_result, source) = fit(std::slice::from_ref(&frame));
        let negative = fit_result.negative();
        assert_eq!(source, BaseSource::Rebate);
        // Every sample in the authored clear plateau is 3000 codes above black.
        let expected = DVec3::splat(3000. / 4031.);
        assert!((negative.calibration.dmin - expected).abs().max_element() < 1. / 65535.);

        // A thin strip still contributes when another frame has enough
        // samples by itself. Each original site votes once in the pooled median.
        let peer = FrameMeasurements {
            camera_to_ap1: scan.info().transforms.unity,
            rebate: rebate_row([expected * 1.1; 80]),
            picture: vec![],
        };
        let other = InversionFrame {
            measurements: &peer,
            ..frame
        };
        let (fit_result, _) = fit(&[frame, other]);
        let negative = fit_result.negative();
        assert!((negative.calibration.dmin - expected).abs().max_element() < 1. / 65535.);
    }

    #[test]
    fn fit_measures_marginal_densities_at_the_guarded_base_in_each_camera_basis() {
        use crate::processing::{Illumination, NegativeKind, corrected_densities};
        let (scan, _, areas) = review_fixture();
        let (_device, queue, renderer) = crate::photographic::test_support::render_context();
        let grid = AnalysisInput::capture(&scan, renderer.evaluation(), &queue, || false)
            .unwrap()
            .unwrap();
        // Roll-0's picture ramp reaches 2048 codes above black. Supply a
        // lower reference so a supported shadow must raise it before the fit.
        let base = DVec3::splat(1800. / 4031.);
        let first = FrameMeasurements {
            camera_to_ap1: scan.info().transforms.unity,
            rebate: rebate_row([base; 80]),
            picture: vec![base * DVec3::new(0.25, 0.38, 0.43); 512],
        };
        let second = FrameMeasurements {
            camera_to_ap1: DMat3::IDENTITY,
            rebate: vec![],
            picture: vec![base * DVec3::new(0.44, 0.31, 0.26); 1024],
        };
        let frames = [&first, &second].map(|measurements| InversionFrame {
            grid: &grid,
            areas: &areas,
            regions: None,
            measurements,
        });
        for illumination in [Illumination::default(), Illumination::NarrowbandRgb {}] {
            let input = NegativeInput {
                calibration: Calibration { dmin: DVec3::ONE },
                kind: NegativeKind::Colour {
                    illumination,
                    gamma_balance: Default::default(),
                },
                characteristic: Default::default(),
            };
            let (fit, source) = fit_inversion(
                renderer.evaluation(),
                &queue,
                &frames,
                input.into(),
                None,
                &|| false,
            )
            .unwrap()
            .unwrap();
            assert_eq!(source, BaseSource::Rebate);
            let fitted = fit.negative();
            assert!(fitted.calibration.dmin.min_element() > base.x * 1.05);
            let density = |frame: &FrameMeasurements, calibration| {
                corrected_densities(
                    frame.picture[0],
                    calibration,
                    illumination,
                    frame.camera_to_ap1,
                )
                .unwrap()
            };
            // Both plateaus exceed 0.5% support. Each channel therefore
            // takes the larger of their two individually corrected densities.
            let spans =
                |calibration| density(&first, calibration).max(density(&second, calibration));
            let expected = spans(fitted.calibration);
            assert_ne!(expected, density(&first, fitted.calibration));
            assert_ne!(expected, density(&second, fitted.calibration));
            let slopes = fitted.gamma_balance().offsets().unwrap().exp();
            let uniform = expected / slopes;
            assert!(
                uniform.max_element() - uniform.min_element() < 2e-5,
                "{uniform}"
            );
            let stale = spans(Calibration { dmin: base }) / slopes;
            assert!(stale.max_element() - stale.min_element() > 1e-4);
        }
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
