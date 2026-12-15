//! Estimate and validate a Film baseline from sampled evidence and a fitted inversion.
use super::supported_frames;
use crate::{
    Error,
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerSnapshot},
    color::Balance,
    evaluation,
    gpu::submission::Queue,
    photographic::{
        camera::SourceGeometry,
        stages::{flat_field::GpuFlatField, grading::Grading, interpretation::InputTransform},
    },
    processing::NegativeInput,
    raw::Rect,
    roll_analysis::{FrameSamples, FrameStatistics, PhotoBalance, Proposal, gpu::ResponseModel},
};
use glam::{DMat3, DVec2, DVec3};
use std::sync::Arc;

const MIN_BALANCE_SAMPLES: usize = 256;
const MIN_EXPOSURE_SAMPLES: usize = 512;
const MAX_LOW_CHROMA_SPREAD: f64 = 0.06;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BalanceSource {
    PhotoVotes(usize),
    LowChromaSpread,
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
    pub photo_balance: PhotoBalance,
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
        negative: NegativeInput,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<(Proposal, BalanceSource)>, Error> {
        let frames = supported_frames(self.frames.iter().map(|frame| FrameSamples {
            camera_to_ap1: frame.domain.camera_to_ap1,
            picture: &frame.picture,
        }))?;
        let mut model = ResponseModel::new(&self.evaluation, &self.queue);
        let (wb, source) = select_balance(self.frames.iter().map(|frame| frame.photo_balance));
        let Some(mut proposal) =
            model.prepare_baseline(&frames, negative, wb, &mut || cancelled())?
        else {
            return Ok(None);
        };
        if wb.is_none() {
            require_balance(&proposal.frames)?;
        }
        if !model.meter_baseline(&mut proposal, &frames, &mut || cancelled())?
            || !check_proposal(
                &self.evaluation,
                self.field.as_deref(),
                self.frames.iter().map(|frame| frame.domain),
                &proposal,
                &cancelled,
            )?
        {
            return Ok(None);
        }
        Ok(Some((proposal, source)))
    }
}

fn select_balance(photos: impl Iterator<Item = PhotoBalance>) -> (Option<Balance>, BalanceSource) {
    let mut votes = Vec::new();
    let mut all_low_chroma = true;
    for photo in photos {
        votes.extend(photo.vote);
        all_low_chroma &= photo
            .chroma_spread
            .is_some_and(|spread| spread < MAX_LOW_CHROMA_SPREAD);
    }
    if votes.is_empty() {
        return (None, BalanceSource::NoPhotoVotes);
    }
    // Chroma-poor positives offer little evidence for predicted scene colour.
    // Keep the normal vote pool unless this holds for the whole roll.
    if all_low_chroma {
        return (None, BalanceSource::LowChromaSpread);
    }

    let median = |coordinate: fn(DVec2) -> f64| {
        let mut values: Vec<_> = votes.iter().copied().map(coordinate).collect();
        values.sort_unstable_by(f64::total_cmp);
        f64::midpoint(values[(values.len() - 1) / 2], values[values.len() / 2]).clamp(-1., 1.)
    };
    let wb = Balance {
        warmth: median(|vote| vote.x),
        tint: median(|vote| vote.y),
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
    pub camera_to_ap1: DMat3,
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
        InputTransform::new(proposal.negative, frame.camera_to_ap1)?;
        let layers = AdjustmentLayerSnapshot::new(vec![AdjustmentLayer::global(*photo)])?;
        Grading::new(
            &evaluation.device().limits(),
            proposal.baseline,
            layers,
            area,
        )?;
        if let Some(field) = field {
            field.validate_matrix(frame.camera_to_ap1, crate::source::MAX_SOURCE_GAIN)?;
            SourceGeometry::new([area.x, area.y, area.width, area.height], [1, 1])?;
        }
    }
    Ok(!cancelled())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_roll_must_support_low_chroma_before_discarding_votes() {
        let quiet = PhotoBalance {
            chroma_spread: Some(0.03),
            vote: Some(DVec2::new(0.4, -0.2)),
        };
        assert_eq!(
            select_balance([quiet, quiet].into_iter()),
            (None, BalanceSource::LowChromaSpread),
        );

        for other in [None, Some(0.2)] {
            let other = PhotoBalance {
                chroma_spread: other,
                vote: Some(DVec2::new(0.2, 0.3)),
            };
            let (balance, source) = select_balance([quiet, quiet, other].into_iter());
            assert_eq!(source, BalanceSource::PhotoVotes(3));
            assert_eq!(
                balance.unwrap(),
                Balance {
                    warmth: 0.4,
                    tint: -0.2
                }
            );
        }
        assert_eq!(
            select_balance([quiet, PhotoBalance::default()].into_iter()),
            (
                Some(Balance {
                    warmth: 0.4,
                    tint: -0.2
                }),
                BalanceSource::PhotoVotes(1)
            ),
        );
    }

    #[test]
    fn no_votes_still_use_the_statistical_path_without_chroma_evidence() {
        assert_eq!(
            select_balance([PhotoBalance::default()].into_iter()),
            (None, BalanceSource::NoPhotoVotes),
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
    fn low_chroma_uses_the_measured_cast_correction_before_metering() {
        use crate::{
            color::{AP1_TO_XYZ, wb_matrix},
            processing::{Calibration, Inversion},
        };

        let (device, queue, _renderer) = crate::photographic::test_support::render_context();
        let evaluation = evaluation::Context::new(&device, Default::default());
        let base = DVec3::new(0.6, 0.7, 0.8);
        let negative = NegativeInput::from(Calibration { dmin: base });
        let scene_cast = Balance {
            warmth: 0.15,
            tint: 0.08,
        };
        let camera_to_ap1 = wb_matrix(scene_cast).unwrap();
        let level = |index| 0.2 + 0.5 * (index as f64 / 256.);
        let picture: Vec<_> = (0..=256).map(|i| base * level(i)).collect();
        let evidence = BaselineEvidence::new(
            evaluation,
            queue,
            None,
            (0..2)
                .map(|_| BaselineFrame {
                    domain: FrameDomain {
                        area: Rect {
                            x: 0,
                            y: 0,
                            width: 64,
                            height: 64,
                        },
                        camera_to_ap1,
                    },
                    picture: picture.clone(),
                    photo_balance: PhotoBalance {
                        chroma_spread: Some(0.),
                        vote: Some(DVec2::new(0.3, -0.3)),
                    },
                })
                .collect(),
        );
        let (proposal, source) = evidence.estimate(negative, || false).unwrap().unwrap();
        assert_eq!(source, BalanceSource::LowChromaSpread);
        let wb = proposal.baseline.wb;
        assert!((wb.warmth + scene_cast.warmth).abs() < 2e-6);
        assert!((wb.tint + scene_cast.tint).abs() < 2e-6);

        // The middle transmission gives the middle luminance of the neutral ramp.
        let median = Inversion::new(negative)
            .unwrap()
            .apply(base * level(128))
            .unwrap()
            .rgb;
        let y = AP1_TO_XYZ.row(1).dot(median);
        assert!((y * proposal.baseline.exposure.exp2() - 0.18).abs() < 2e-6);
        assert!(proposal.photos.iter().all(|photo| photo.exposure == 0.));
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
