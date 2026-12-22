//! Validated shader constants for photographic processing.

use crate::{
    Error,
    color::film_wb_matrix,
    processing::{FilmBaseline, exposure_multiplier},
};
use bytemuck::Zeroable;
use glam::{DMat3, Vec4};

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ProcessingParameters {
    pub(crate) post: [Vec4; 3],
    graded: u32,
    pub(crate) log_roll_gain: f32,
    _padding: [u32; 2],
}

// A common ACES source-display convention, not a camera exposure calibration or JPEG fit.
const SOURCE_PREVIEW_EXPOSURE: f64 = 1.0;

impl ProcessingParameters {
    pub const BYTE_LEN: usize = std::mem::size_of::<Self>();

    #[cfg(test)]
    pub(crate) fn graded(&self) -> bool {
        self.graded != 0
    }

    pub(crate) fn photographic(baseline: FilmBaseline) -> Result<Self, Error> {
        let post = CameraMatrix::new(film_wb_matrix(baseline.wb))?;
        let gain = baseline.gain();
        Ok(Self {
            post: post.columns,
            log_roll_gain: gain.ln() as f32,
            graded: 1,
            ..Self::zeroed()
        })
    }

    pub fn source() -> Self {
        Self {
            post: matrix_columns(DMat3::IDENTITY),
            ..Self::zeroed()
        }
    }

    /// Apply a resolved AP1 viewing transform and EV relative to the source-preview baseline.
    pub fn source_preview(exposure: f64, transform: DMat3) -> Result<Self, Error> {
        let gain = SOURCE_PREVIEW_EXPOSURE.exp2() * exposure_multiplier(exposure)?;
        Self::source_with_matrix(transform * gain)
    }

    pub fn source_inspection(exposure: f64) -> Result<Self, Error> {
        Self::source_with_gain(exposure_multiplier(exposure)?)
    }

    fn source_with_gain(gain: f64) -> Result<Self, Error> {
        Self::source_with_matrix(DMat3::IDENTITY * gain)
    }

    pub(crate) fn source_with_matrix(matrix: DMat3) -> Result<Self, Error> {
        let post = CameraMatrix::new(matrix)?;
        Ok(Self {
            post: post.columns,
            ..Self::source()
        })
    }
}

pub(crate) fn matrix_columns(matrix: DMat3) -> [Vec4; 3] {
    [matrix.x_axis, matrix.y_axis, matrix.z_axis].map(|v| v.as_vec3().extend(0.0))
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct CameraMatrix {
    pub(crate) columns: [Vec4; 3],
}

impl CameraMatrix {
    pub(crate) fn new(matrix: DMat3) -> Result<Self, Error> {
        let columns = matrix_columns(matrix);
        if columns.iter().any(|v| !v.is_finite()) {
            return Err(Error::Gpu(
                "camera matrix cannot be represented for GPU conversion".into(),
            ));
        }
        Ok(Self { columns })
    }
}
