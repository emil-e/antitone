//! Physical frame qualification and fixed-size posing from immutable bounded captures.
use super::*;
use crate::spatial_metadata::{Input, Metadata};
use serde::Serialize;

mod scene;
#[cfg(test)]
mod shape;
mod workers;

pub use workers::SpatialWorkers;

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
            input.development.layout.active_area.into(),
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
    white_balance: [f64; 4],
    checkpoint: impl Fn() -> Result<(), String> + Sync,
) -> Result<Metadata, String> {
    SpatialWorkers::new(frames.len()).prepare(frames, white_balance, checkpoint)
}

impl SpatialWorkers {
    pub fn prepare(
        &self,
        mut frames: Vec<FrameInput>,
        white_balance: [f64; 4],
        checkpoint: impl Fn() -> Result<(), String> + Sync,
    ) -> Result<Metadata, String> {
        crate::source::validate_white_balance(white_balance).map_err(|error| error.to_string())?;
        frames.sort_by_key(|frame| frame.input.source.0);
        if frames
            .windows(2)
            .any(|pair| pair[0].input.source == pair[1].input.source)
        {
            return Err("duplicate spatial source identity".into());
        }
        checkpoint()?;
        if frames.is_empty() {
            return Ok(Metadata::default());
        }
        let metadata = Metadata {
            roll: Some(scene::prepare(frames, white_balance, self, &checkpoint)?),
            ..Metadata::default()
        };
        metadata.validate().map_err(|e| e.to_string())?;
        checkpoint()?;
        Ok(metadata)
    }
}
