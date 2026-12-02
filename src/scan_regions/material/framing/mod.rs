//! Physical frame qualification and fixed-size posing from immutable bounded captures.
use super::*;
use crate::{
    project::Development,
    spatial_metadata::{Input, Metadata},
};
use serde::Serialize;

mod scene;
#[cfg(test)]
mod shape;
mod workers;

pub(crate) use workers::SpatialWorkers;

/// One bounded, immutable camera-RGB capture. Native developments and UI state are not retained.
pub struct FrameInput {
    input: Input,
    capture: Capture,
    evidence: Evidence,
}

impl FrameInput {
    pub fn new(
        input: Input,
        size: [u32; 2],
        rgb: Vec<[f32; 3]>,
        evidence: Evidence,
    ) -> Result<Self, Error> {
        input.development.validate()?;
        let capture = Capture::new(
            input.development.active_area.into(),
            size,
            rgb,
            evidence.clone(),
        )?;
        Ok(Self {
            input,
            capture,
            evidence,
        })
    }
}

/// CPU preparation only; callers own acquisition and publication. The checkpoint
/// must be safe to call concurrently from photo workers.
pub fn prepare_spatial(
    frames: Vec<FrameInput>,
    development: Development,
    checkpoint: impl Fn() -> Result<(), String> + Sync,
) -> Result<Metadata, String> {
    SpatialWorkers::new(frames.len()).prepare(frames, development, checkpoint)
}

impl SpatialWorkers {
    pub(crate) fn prepare(
        &self,
        mut frames: Vec<FrameInput>,
        development: Development,
        checkpoint: impl Fn() -> Result<(), String> + Sync,
    ) -> Result<Metadata, String> {
        development.validate().map_err(|e| e.to_string())?;
        frames.sort_by_key(|frame| frame.input.source.0);
        if frames
            .windows(2)
            .any(|pair| pair[0].input.source == pair[1].input.source)
        {
            return Err("duplicate spatial source identity".into());
        }
        checkpoint()?;
        let mut groups: Vec<Vec<FrameInput>> = vec![];
        for frame in frames {
            if let Some(group) = groups.iter_mut().find(|group| {
                group[0].capture.area == frame.capture.area
                    && group[0].capture.size == frame.capture.size
                    && group[0].input.development.camera_basis()
                        == frame.input.development.camera_basis()
            }) {
                group.push(frame);
            } else {
                groups.push(vec![frame]);
            }
        }

        let mut metadata = Metadata::default();
        for group in groups {
            checkpoint()?;
            let mut inputs = vec![];
            let mut captures = vec![];
            let mut evidence = vec![];
            for frame in group {
                inputs.push(frame.input);
                captures.push(frame.capture);
                evidence.push(frame.evidence);
            }
            metadata.groups.push(scene::prepare(
                &captures,
                &evidence,
                inputs,
                development.clone(),
                self,
                &checkpoint,
            )?);
        }
        metadata.validate().map_err(|e| e.to_string())?;
        checkpoint()?;
        Ok(metadata)
    }
}
