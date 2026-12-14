//! Estimate and validate a Film baseline from sampled evidence and a fitted inversion.
use super::supported_frames;
use crate::{
    Error,
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerSnapshot},
    evaluation,
    gpu::submission::Queue,
    photographic::{
        camera::SourceGeometry,
        stages::{flat_field::GpuFlatField, grading::Grading, interpretation::InputTransform},
    },
    processing::NegativeInput,
    raw::Rect,
    roll_analysis::{FrameSamples, FrameStatistics, Proposal, gpu::ResponseModel},
};
use glam::{DMat3, DVec2, DVec3};
use std::sync::Arc;

const MIN_BALANCE_SAMPLES: usize = 256;
const MIN_EXPOSURE_SAMPLES: usize = 512;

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
        votes: &[DVec2],
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Proposal>, Error> {
        let frames = supported_frames(self.frames.iter().map(|frame| FrameSamples {
            camera_to_ap1: frame.domain.camera_to_ap1,
            picture: &frame.picture,
        }))?;
        let mut model = ResponseModel::new(&self.evaluation, &self.queue);
        let wb = median_wb(votes);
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
        Ok(Some(proposal))
    }
}

fn median_wb(votes: &[DVec2]) -> Option<crate::color::Balance> {
    if votes.is_empty() {
        return None;
    }
    let median = |coordinate: fn(DVec2) -> f64| {
        let mut values: Vec<_> = votes.iter().copied().map(coordinate).collect();
        values.sort_unstable_by(f64::total_cmp);
        f64::midpoint(values[(values.len() - 1) / 2], values[values.len() / 2]).clamp(-1., 1.)
    };
    Some(crate::color::Balance {
        warmth: median(|vote| vote.x),
        tint: median(|vote| vote.y),
    })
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
