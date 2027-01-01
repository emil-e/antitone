//! Prepare and interpret the fixed capture-pose evidence for the two photo heads.
use super::CameraSampler;
use crate::{
    Error, evaluation,
    geometry::{Orientation, QuarterTurns, SourceOrientation, SourcePoint, SourceRegion},
    gpu::submission::Queue,
    photo_inference::{Heads, PhotoAnalysis},
    photographic::stages::flat_field::GpuFlatField,
    processing::NegativeInput,
    scan::AnalysisInput,
    scan_regions::Areas,
};
use glam::Vec3;
use std::sync::Arc;

pub struct PhotoEvidence<'a> {
    pub grid: &'a Arc<AnalysisInput>,
    pub scan_basis: crate::processing::InputBasis,
    pub scan: Orientation,
    pub capture_pose: Option<Orientation>,
    pub picture: [[f64; 2]; 4],
    pub negative: NegativeInput,
}

#[derive(Clone, Copy)]
pub struct PhotoPrediction {
    pub vote: Option<glam::DVec2>,
    pub pose: Option<Orientation>,
}

/// The backend supplies requested heads via one forward. A failed model is a per-photo
/// abstention, distinct from a failed camera read or a cancelled preparation.
pub type ModelPrediction = Result<Option<PhotoPrediction>, Error>;

pub fn predict_photo(
    evaluation: &evaluation::Context,
    queue: &Queue,
    correction: Option<Arc<GpuFlatField>>,
    evidence: PhotoEvidence<'_>,
    cancelled: &impl Fn() -> bool,
    infer: impl FnOnce([usize; 2], &[Vec3], &[bool], Heads) -> Result<Option<PhotoAnalysis>, Error>,
) -> Result<Option<ModelPrediction>, Error> {
    let PhotoEvidence {
        grid,
        scan_basis,
        scan,
        capture_pose,
        picture,
        negative,
    } = evidence;
    let coverage = Areas::coverage(picture)?;
    let ([width, height], sites) = grid.photo_sites();
    let source = SourceOrientation::new(
        SourceRegion {
            x: 0,
            y: 0,
            width,
            height,
        },
        scan,
        capture_pose.unwrap_or_default(),
    )?;
    let size = source.size().map(|n| n as usize);
    let mut support = vec![false; size[0] * size[1]];
    let mut indices = vec![0; support.len()];
    for (i, site) in sites.enumerate() {
        let [x, y] = source
            .source_to_oriented(SourcePoint([
                (i % width as usize) as f64 + 0.5,
                (i / width as usize) as f64 + 0.5,
            ]))
            .0;
        let index = y as usize * size[0] + x as usize;
        indices[index] = site;
        support[index] = coverage.weight(grid.position(site)?) > 0.999;
    }
    if !support.iter().any(|&inside| inside) {
        return Ok(Some(Ok(None)));
    }

    let sampler = CameraSampler::captured(evaluation, queue, grid.clone(), correction)?;
    let Some(rgb) = sampler.photo_positive(indices, negative, scan_basis, &mut || cancelled())?
    else {
        return Ok(None);
    };
    let picture: Vec<_> = rgb.into_iter().map(|pixel| pixel.as_vec3()).collect();
    if cancelled() {
        return Ok(None);
    }

    let heads = if negative.is_colour() {
        Heads::Both
    } else {
        Heads::Orientation
    };
    Ok(Some(infer(size, &picture, &support, heads).map(|result| {
        result.map(|photo| PhotoPrediction {
            vote: photo.vote,
            pose: capture_pose.zip(photo.turn).map(|(mut pose, turn)| {
                let turns = match turn {
                    QuarterTurns::Zero => 0,
                    QuarterTurns::One => 1,
                    QuarterTurns::Two => 2,
                    QuarterTurns::Three => 3,
                };
                for _ in 0..turns {
                    pose.turn_clockwise();
                }
                pose
            }),
        })
    })))
}
