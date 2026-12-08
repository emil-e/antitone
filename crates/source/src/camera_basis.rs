//! Express decoder camera bases in the application's reference colour spaces.

use crate::Error;
#[cfg(feature = "native")]
use antitone_raw::CameraBasis;
use glam::{DMat3, DVec3};

pub const AP1_TO_XYZ: DMat3 = DMat3::from_cols(
    DVec3::new(
        0.6624541811085053,
        0.27222871678091454,
        -0.005574649490394108,
    ),
    DVec3::new(
        0.13400420645643313,
        0.6740817658111483,
        0.004060733528982826,
    ),
    DVec3::new(0.1561876870049078, 0.05368951740793705, 1.0103391003129971),
);

pub const BRADFORD: DMat3 = DMat3::from_cols(
    DVec3::new(0.8951, -0.7502, 0.0389),
    DVec3::new(0.2664, 1.7135, -0.0685),
    DVec3::new(-0.1614, 0.0367, 1.0296),
);

pub fn validate_camera_matrix(matrix: DMat3) -> Result<(), Error> {
    // Test independence in each column's own units. Fixed normalization and unequal
    // channel scales must not turn an independent, representable transform into a singular one.
    let normalized = |column: DVec3| column / column.abs().max_element();
    let determinant = DMat3::from_cols(
        normalized(matrix.x_axis),
        normalized(matrix.y_axis),
        normalized(matrix.z_axis),
    )
    .determinant();
    if !matrix.is_finite() || !determinant.is_finite() || determinant.abs() <= 1e-12 {
        return Err(Error::InvalidParameter("invalid camera-to-AP1 matrix"));
    }
    Ok(())
}

#[cfg(feature = "native")]
const SRGB_TO_XYZ: DMat3 = DMat3::from_cols(
    DVec3::new(0.4124564, 0.2126729, 0.0193339),
    DVec3::new(0.3575761, 0.7151522, 0.1191920),
    DVec3::new(0.1804375, 0.0721750, 0.9503041),
);

#[cfg(feature = "native")]
pub(crate) fn camera_to_srgb(basis: CameraBasis) -> DMat3 {
    match basis {
        CameraBasis::LinearSrgb(camera) => camera,
        CameraBasis::XyzD50 { camera, .. } => {
            SRGB_TO_XYZ.inverse()
                * adaptation(dng_white(), DVec3::new(0.95047, 1., 1.08883))
                * camera
        }
    }
}

#[cfg(feature = "native")]
fn dng_white() -> DVec3 {
    // The DNG SDK PCS uses this exact D50 chromaticity.
    DVec3::new(0.3457 / 0.3585, 1., (1. - 0.3457 - 0.3585) / 0.3585)
}

#[cfg(feature = "native")]
fn adaptation(source: DVec3, target: DVec3) -> DMat3 {
    BRADFORD.inverse() * DMat3::from_diagonal((BRADFORD * target) / (BRADFORD * source)) * BRADFORD
}

#[cfg(feature = "native")]
pub(crate) fn camera_to_ap1(basis: CameraBasis) -> Result<DMat3, Error> {
    let target_white = AP1_TO_XYZ * DVec3::ONE;
    match basis {
        CameraBasis::XyzD50 { camera, .. } => {
            let matrix = AP1_TO_XYZ.inverse() * adaptation(dng_white(), target_white) * camera;
            validate_camera_matrix(matrix)?;
            Ok(matrix)
        }
        CameraBasis::LinearSrgb(camera) => {
            if !camera.is_finite() || camera.determinant().abs() < 1e-8 {
                return Err(Error::Raw("invalid camera-to-sRGB matrix".into()));
            }
            let source_white = DVec3::new(0.95047, 1.0, 1.08883);
            Ok(
                AP1_TO_XYZ.inverse()
                    * adaptation(source_white, target_white)
                    * SRGB_TO_XYZ
                    * camera,
            )
        }
    }
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;

    #[test]
    fn d65_to_d60_preserves_neutral_and_rejects_missing_camera_matrix() {
        let neutral = camera_to_ap1(CameraBasis::LinearSrgb(DMat3::IDENTITY)).unwrap() * DVec3::ONE;
        assert!((neutral - DVec3::ONE).abs().max_element() < 2e-7);
        assert!(camera_to_ap1(CameraBasis::LinearSrgb(DMat3::ZERO)).is_err());
    }
}
