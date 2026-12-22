//! Estimate Film inversion and the shared baseline from captured roll evidence.
use crate::{
    Error,
    color::{AP1_TO_XYZ, Balance, wb_matrix},
    grade::GradeSettings,
    processing::{FilmBaseline, NegativeInput},
};
use glam::{DMat3, DVec3};

mod anchor_spans;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub mod gpu;
mod median_wb;

pub use anchor_spans::balance_from_spans;

pub const MAX_SAMPLES_PER_FRAME: usize = 8192;

/// Eligible picture samples at original camera sites, with their photograph's camera mapping.
/// Frames may have no picture samples; estimators declare their support needs.
#[derive(Debug, Clone, Copy)]
pub struct FrameSamples<'a> {
    pub camera_to_ap1: DMat3,
    pub picture: &'a [DVec3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameStatistics {
    pub balance_samples: usize,
    pub exposure_samples: usize,
}

/// A transient proposal, not an installed grade.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    pub negative: NegativeInput,
    pub baseline: FilmBaseline,
    pub photos: Vec<GradeSettings>,
    pub frames: Vec<FrameStatistics>,
}

fn quantile(values: &mut [f64], fraction: f64) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let at = (values.len() - 1) as f64 * fraction;
    let low = at.floor() as usize;
    let high = at.ceil() as usize;
    // Weighted form avoids overflowing a finite median's intermediate sum.
    values[low] * (1. - (at - low as f64)) + values[high] * (at - low as f64)
}

fn centre_sample<T: Copy>(pixels: &[T], count: usize, i: usize) -> T {
    pixels[(2 * i + 1) * pixels.len() / (2 * count)]
}
