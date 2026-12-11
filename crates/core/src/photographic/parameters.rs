//! Validated shader constants for photographic processing.

use crate::{
    Error,
    color::film_wb_matrix,
    processing::{FilmBaseline, InputInterpretation, NegativeInput, exposure_multiplier},
    source::{MAX_SOURCE_GAIN, validate_camera_matrix},
};
use bytemuck::Zeroable;
use glam::{DMat3, DVec3, Vec4};

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ProcessingParameters {
    pub(crate) dmin: Vec4,
    pub(crate) gamma: Vec4,
    pub(crate) post: [Vec4; 3],
    /// Toe, Shoulder, log of the ISO divisor, padding.
    pub(crate) shape: Vec4,
    pub(crate) tail: [Vec4; 3],
    /// Named input stage for the shader; `STAGE_SOURCE` also means "not graded".
    pub(crate) stage: u32,
    pub(crate) log_roll_gain: f32,
    _padding: [u32; 2],
}

pub(crate) const STAGE_SOURCE: u32 = 0;
pub(crate) const STAGE_NEGATIVE: u32 = 1;
pub(crate) const STAGE_DIGITAL: u32 = 2;

// A common ACES source-display convention, not a camera exposure calibration or JPEG fit.
const SOURCE_PREVIEW_EXPOSURE: f64 = 1.0;

impl ProcessingParameters {
    pub const BYTE_LEN: usize = std::mem::size_of::<Self>();

    /// Whether the result is a positive eligible for adjustment-layer grading.
    pub(crate) fn graded(&self) -> bool {
        self.stage != STAGE_SOURCE
    }

    // Working-view and repair entrypoints share this layout; only baseline fields are populated.
    pub(crate) fn photographic(baseline: FilmBaseline) -> Result<Self, Error> {
        let post = CameraMatrix::new(film_wb_matrix(baseline.wb))?;
        let gain = baseline.gain();
        Ok(Self {
            post: post.columns,
            log_roll_gain: gain.ln() as f32,
            stage: STAGE_DIGITAL,
            ..Self::zeroed()
        })
    }

    pub fn source() -> Self {
        Self {
            dmin: Vec4::ZERO,
            post: matrix_columns(DMat3::IDENTITY),
            tail: [Vec4::ZERO; 3],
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

    pub fn positive(
        negative: impl Into<NegativeInput>,
        baseline: FilmBaseline,
        camera_to_ap1: DMat3,
    ) -> Result<Self, Error> {
        let negative = negative.into();
        validate_camera_matrix(camera_to_ap1)?;
        CameraMatrix::new(camera_to_ap1)?;
        let response = negative.parameters()?;
        let gain = baseline.gain();
        let matrix = film_wb_matrix(baseline.wb);
        let reference = packed_constants(response.base, 0.)?;
        let gamma = packed_constants(response.gammas, 0.)?;
        let shape = Vec4::new(
            response.shape.toe as f32,
            response.shape.shoulder as f32,
            response.log_divisor as f32,
            0.,
        );
        let mut tail = [Vec4::ZERO; 3];
        for (output, &[density, value, slope]) in tail.iter_mut().zip(&response.tail) {
            *output = packed_constants(DVec3::new(density, value * gain, slope * gain), 0.)?;
        }
        let post = CameraMatrix::new(matrix)?;
        let result = Self {
            dmin: reference,
            gamma,
            shape,
            tail,
            post: post.columns,
            stage: STAGE_NEGATIVE,
            log_roll_gain: gain.ln() as f32,
            _padding: [0; 2],
        };
        // GPU arithmetic may flush subnormal references to zero before division/logarithms.
        if !result.dmin.is_finite()
            || result.dmin.truncate().min_element() < f32::MIN_POSITIVE
            || !result.gamma.is_finite()
            || result.post.iter().any(|v| !v.is_finite())
            || !result.shape.is_finite()
        {
            return Err(Error::Gpu(
                "processing parameters cannot be represented in f32".into(),
            ));
        }
        Ok(result)
    }

    /// Digital interpretation is identity; Baseline exposure rides in the post-conversion matrix.
    pub fn digital(baseline: FilmBaseline, camera_to_ap1: DMat3) -> Result<Self, Error> {
        validate_camera_matrix(camera_to_ap1)?;
        CameraMatrix::new(camera_to_ap1)?;
        let gain = baseline.gain();
        let post = CameraMatrix::new(film_wb_matrix(baseline.wb) * gain)?;
        Ok(Self {
            post: post.columns,
            stage: STAGE_DIGITAL,
            ..Self::zeroed()
        })
    }

    /// Build packed parameters, interpreting source samples through `stage`.
    pub fn interpret(
        input: impl Into<InputInterpretation>,
        baseline: FilmBaseline,
        camera_to_ap1: DMat3,
    ) -> Result<Self, Error> {
        let input = input.into();
        match input {
            InputInterpretation::Digital => Self::digital(baseline, camera_to_ap1),
            crate::processing::InputInterpretation::Film(
                crate::processing::FilmInterpretation::Negative { .. },
            ) => {
                let negative = input.negative_input().ok_or(Error::InvalidCalibration {
                    channel: 0,
                    reason: "measure Dmin",
                })?;
                Self::positive(negative, baseline, camera_to_ap1)
            }
        }
    }
}

pub(crate) fn packed_constants(value: DVec3, w: f64) -> Result<Vec4, Error> {
    let packed = value.as_vec3().extend(w as f32);
    if !packed.is_finite() {
        return Err(Error::Gpu(
            "processing constants exceed the f32 range".into(),
        ));
    }
    Ok(packed)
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
    pub(crate) fn require_source(matrix: DMat3, continuous: bool) -> Result<(), Error> {
        validate_camera_matrix(matrix)?;
        Self::new(matrix)?;
        if continuous {
            Self::new(matrix * MAX_SOURCE_GAIN)?;
        }
        Ok(())
    }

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
