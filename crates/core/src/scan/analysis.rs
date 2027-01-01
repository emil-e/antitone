//! Retained original camera sites for roll analysis.

#[cfg(any(test, feature = "test-fixtures"))]
use super::LoadedCapture;
use crate::{Error, evaluation::Context, gpu::submission::Queue, raw::Rect};
use glam::DVec3;
use std::sync::Arc;
type Result<T> = std::result::Result<T, Error>;

mod input;
mod sites;
pub use input::AnalysisInput;
