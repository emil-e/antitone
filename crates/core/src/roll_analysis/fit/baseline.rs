//! Estimate and validate a Film baseline from sampled evidence and a fitted inversion.
use super::supported_frames;
use crate::{
    Error,
    adjustment_layers::AdjustmentLayer,
    color::Balance,
    evaluation,
    gpu::submission::Queue,
    grade::GradingSnapshot,
    photographic::{
        camera::SourceGeometry,
        graph::camera_response,
        stages::{flat_field::GpuFlatField, grading::Grading, interpretation::InputTransform},
    },
    raw::Rect,
    roll_analysis::{
        FittedInversion, FrameSamples, FrameStatistics, Proposal, anchor_spans,
        response::ResponseModel,
    },
};
use glam::{DMat2, DVec2, DVec3};
use std::sync::Arc;

const MIN_BALANCE_SAMPLES: usize = 256;
const MIN_EXPOSURE_SAMPLES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BalanceSource {
    PhotoVotes(usize),
    BlackAndWhite,
    NoPhotoVotes,
}

/// Captured measurements and execution resources for estimating and validating a baseline.
pub struct BaselineEvidence {
    evaluation: evaluation::Context,
    queue: Queue,
    field: Option<Arc<GpuFlatField>>,
    frames: Vec<BaselineFrame>,
}

pub struct BaselineFrame {
    pub domain: FrameDomain,
    pub picture: Vec<DVec3>,
    pub photo_balance: Option<DVec2>,
}

impl BaselineEvidence {
    pub fn new(
        evaluation: evaluation::Context,
        queue: Queue,
        field: Option<Arc<GpuFlatField>>,
        frames: Vec<BaselineFrame>,
    ) -> Self {
        Self {
            evaluation,
            queue,
            field,
            frames,
        }
    }

    pub fn estimate(
        &self,
        inversion: FittedInversion,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<(Proposal, BalanceSource)>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let frames = supported_frames(self.frames.iter().map(|frame| FrameSamples {
            scan_basis: frame.domain.scan_basis,
            picture: &frame.picture,
        }))?;
        let negative = inversion.negative();
        let (wb, source) = if negative.is_colour() {
            select_balance(
                self.frames.iter().filter_map(|frame| frame.photo_balance),
                inversion.wb_axes,
            )
        } else {
            (Some(Balance::default()), BalanceSource::BlackAndWhite)
        };
        let model = ResponseModel::new(&self.evaluation, &self.queue);
        let Some(positives) = model.measure(&frames, &cancelled, |camera, matrix| {
            camera_response::positive(camera, negative, matrix)
        })?
        else {
            return Ok(None);
        };
        let Some(proposal) = anchor_spans::baseline(&positives, negative, wb, &cancelled)? else {
            return Ok(None);
        };
        if wb.is_none() {
            require_balance(&proposal.frames)?;
        }
        if !check_proposal(
            &self.evaluation,
            self.field.as_deref(),
            self.frames.iter().map(|frame| frame.domain),
            &proposal,
            &cancelled,
        )? {
            return Ok(None);
        }
        Ok(Some((proposal, source)))
    }
}

fn select_balance(
    photos: impl Iterator<Item = DVec2>,
    axes: DMat2,
) -> (Option<Balance>, BalanceSource) {
    let votes: Vec<_> = photos.map(|vote| axes.transpose() * vote).collect();
    if votes.is_empty() {
        return (None, BalanceSource::NoPhotoVotes);
    }
    let median = |coordinate: fn(DVec2) -> f64| {
        let mut values: Vec<_> = votes.iter().copied().map(coordinate).collect();
        values.sort_unstable_by(f64::total_cmp);
        f64::midpoint(values[(values.len() - 1) / 2], values[values.len() / 2])
    };
    // Control bounds apply in Warmth/Tint, not along the fitted plane axes.
    let correction = axes * DVec2::new(median(|vote| vote.x), median(|vote| vote.y));
    let wb = Balance {
        warmth: correction.x.clamp(-1., 1.),
        tint: correction.y.clamp(-1., 1.),
    };
    (Some(wb), BalanceSource::PhotoVotes(votes.len()))
}

fn require_balance(frames: &[FrameStatistics]) -> Result<(), Error> {
    if frames.iter().map(|f| f.balance_samples).sum::<usize>() < MIN_BALANCE_SAMPLES {
        return Err(Error::UnusableSample(
            "too few usable roll picture samples for white balance",
        ));
    }
    Ok(())
}

fn require_exposure(frames: &[FrameStatistics]) -> Result<(), Error> {
    if frames.iter().map(|f| f.exposure_samples).sum::<usize>() < MIN_EXPOSURE_SAMPLES {
        return Err(Error::UnusableSample(
            "too few positive roll picture samples for exposure",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct FrameDomain {
    pub area: Rect,
    pub scan_basis: crate::processing::InputBasis,
    pub source_gain: f64,
}

/// Admit a proposed baseline against each captured source's numerical domain.
pub fn check_proposal(
    evaluation: &evaluation::Context,
    field: Option<&GpuFlatField>,
    domains: impl ExactSizeIterator<Item = FrameDomain>,
    proposal: &Proposal,
    cancelled: &impl Fn() -> bool,
) -> Result<bool, Error> {
    if proposal.frames.len() != domains.len() || proposal.photos.len() != domains.len() {
        return Err(Error::UnusableSample("analysis statistics count changed"));
    }
    require_exposure(&proposal.frames)?;
    for (frame, photo) in domains.zip(&proposal.photos) {
        if cancelled() {
            return Ok(false);
        }
        let area = frame.area;
        InputTransform::new(proposal.negative, frame.scan_basis)?
            .validate_source_range(field, frame.source_gain)?;
        let layers = GradingSnapshot::new(vec![AdjustmentLayer::global(*photo)])?;
        Grading::new(
            &evaluation.device().limits(),
            proposal.baseline,
            layers,
            area,
        )?;
        if field.is_some() {
            SourceGeometry::new([area.x, area.y, area.width, area.height], [1, 1])?;
        }
    }
    Ok(!cancelled())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_medians_use_plane_axes_but_only_slider_coordinates_are_bounded() {
        let axes = DMat2::from_angle(std::f64::consts::FRAC_PI_4);
        // Independent slider medians would give zero. In the rotated
        // basis the middle coordinates are (0.6 / sqrt(2), 0).
        let votes = [DVec2::ZERO, DVec2::X * 0.6, DVec2::Y * 0.6];
        let (balance, source) = select_balance(votes.into_iter(), axes);
        assert_eq!(source, BalanceSource::PhotoVotes(3));
        let balance = balance.unwrap();
        assert!((balance.warmth - 0.3).abs() < 1e-12);
        assert!((balance.tint - 0.3).abs() < 1e-12);

        let vote = DVec2::new(1.2, 0.8);
        let (bounded, _) = select_balance([vote].into_iter(), axes);
        let bounded = bounded.unwrap();
        assert_eq!(bounded.warmth, 1.);
        assert!((bounded.tint - 0.8).abs() < 1e-12);
    }

    #[test]
    fn every_photo_vote_counts_once_in_the_coordinate_medians() {
        let vote = DVec2::new(0.4, -0.2);
        let (balance, source) = select_balance(
            [vote, vote, DVec2::new(0.2, 0.3)].into_iter(),
            DMat2::IDENTITY,
        );
        assert_eq!(source, BalanceSource::PhotoVotes(3));
        assert_eq!(
            balance.unwrap(),
            Balance {
                warmth: 0.4,
                tint: -0.2
            }
        );
        assert_eq!(
            select_balance(std::iter::empty(), DMat2::IDENTITY),
            (None, BalanceSource::NoPhotoVotes)
        );
    }

    #[test]
    fn balance_requires_256_usable_samples_across_frames() {
        let mut frames = [
            FrameStatistics {
                balance_samples: 128,
                exposure_samples: 0,
            },
            FrameStatistics {
                balance_samples: 0,
                exposure_samples: 0,
            },
            FrameStatistics {
                balance_samples: 127,
                exposure_samples: 0,
            },
        ];
        assert!(require_balance(&frames).is_err());
        frames[2].balance_samples = 128;
        assert!(require_balance(&frames).is_ok());
    }

    #[test]
    fn monochrome_material_ignores_votes_and_colour_material_uses_them_on_a_grey_ramp() {
        use crate::color::{AP1_TO_XYZ, wb_matrix};
        use crate::processing::{Calibration, InputPipeline, NegativeInput};

        let (device, queue, _renderer) = crate::photographic::test_support::render_context();
        let evaluation = evaluation::Context::new(&device, Default::default());
        let calibration = Calibration {
            dmin: DVec3::new(0.6, 0.7, 0.8),
        };
        let vote = DVec2::new(0.3, -0.3);
        let middle = calibration.dmin * 0.45;
        let picture: Vec<_> = (0..=512)
            .map(|i| calibration.dmin * (0.2 + 0.5 * (i as f64 / 512.)))
            .collect();
        let domain = FrameDomain {
            area: [0, 0, 64, 64].into(),
            scan_basis: glam::DMat3::IDENTITY.into(),
            source_gain: crate::capture::MAX_SOURCE_GAIN,
        };
        for negative in [
            NegativeInput::from(calibration),
            NegativeInput::black_and_white(calibration),
        ] {
            let frame = BaselineFrame {
                domain,
                picture: picture.clone(),
                photo_balance: Some(vote),
            };
            let evidence =
                BaselineEvidence::new(evaluation.clone(), queue.clone(), None, vec![frame]);
            let (proposal, source) = evidence
                .estimate(FittedInversion::unconstrained(negative), || false)
                .unwrap()
                .unwrap();
            let wb = proposal.baseline.wb;
            if negative.is_colour() {
                assert_eq!(source, BalanceSource::PhotoVotes(1));
                assert_eq!(
                    wb,
                    Balance {
                        warmth: vote.x,
                        tint: vote.y
                    }
                );
            } else {
                assert_eq!(source, BalanceSource::BlackAndWhite);
                assert_eq!(wb, Balance::default());
            }
            assert_eq!(proposal.frames[0].balance_samples, 0);

            // The middle transmission gives the middle luminance of the neutral ramp.
            let median = InputPipeline::new(negative, domain.scan_basis)
                .unwrap()
                .apply(middle)
                .unwrap()
                .rgb;
            let y = (AP1_TO_XYZ * wb_matrix(wb).unwrap() * median).y;
            assert!((y * proposal.baseline.exposure.exp2() - 0.18).abs() < 2e-6);
            assert!(proposal.photos.iter().all(|photo| photo.exposure == 0.));
        }
    }

    #[test]
    fn exposure_requires_512_positive_samples_across_frames() {
        let mut frames = [
            FrameStatistics {
                balance_samples: 0,
                exposure_samples: 256,
            },
            FrameStatistics {
                balance_samples: 0,
                exposure_samples: 0,
            },
            FrameStatistics {
                balance_samples: 0,
                exposure_samples: 255,
            },
        ];
        assert!(require_exposure(&frames).is_err());
        frames[2].exposure_samples = 256;
        assert!(require_exposure(&frames).is_ok());
    }
}
