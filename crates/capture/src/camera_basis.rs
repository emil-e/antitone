//! Express decoder camera bases in the application's reference colour spaces.

use crate::Error;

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

#[cfg(feature = "dng-sdk")]
fn dng_white() -> DVec3 {
    // The DNG SDK PCS uses this exact D50 chromaticity.
    DVec3::new(0.3457 / 0.3585, 1., (1. - 0.3457 - 0.3585) / 0.3585)
}

#[cfg(feature = "native")]
fn adaptation(source: DVec3, target: DVec3) -> DMat3 {
    BRADFORD.inverse() * DMat3::from_diagonal((BRADFORD * target) / (BRADFORD * source)) * BRADFORD
}

#[cfg(feature = "native")]
fn xyz_to_ap1(white: DVec3) -> DMat3 {
    AP1_TO_XYZ.inverse() * adaptation(white, AP1_TO_XYZ * DVec3::ONE)
}

#[cfg(feature = "native")]
fn srgb_to_ap1() -> DMat3 {
    xyz_to_ap1(DVec3::new(0.95047, 1., 1.08883)) * SRGB_TO_XYZ
}

/// Linear transforms from the same unbalanced camera light into AP1.
/// The unity basis characterizes a scanner independently of its viewing white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraTransforms {
    pub unity: DMat3,
    pub daylight: Option<DMat3>,
    pub as_shot: Option<DMat3>,
}

#[cfg(feature = "native")]
impl From<&antitone_raw::capture::Colour> for CameraTransforms {
    fn from(colour: &antitone_raw::capture::Colour) -> Self {
        use antitone_raw::capture::Colour;

        match colour {
            Colour::Matrix {
                to_linear_srgb,
                daylight,
                as_shot,
            } => {
                let unity = srgb_to_ap1() * *to_linear_srgb;
                let balanced = |gains| unity * DMat3::from_diagonal(DVec3::from_array(gains));
                Self {
                    unity,
                    daylight: daylight.map(balanced),
                    as_shot: as_shot.map(balanced),
                }
            }
            #[cfg(feature = "dng-sdk")]
            Colour::Profile(profile) => {
                // Profile conversions already account for the selected camera neutral.
                let pcs = xyz_to_ap1(dng_white());
                Self {
                    unity: pcs * profile.unity_to_xyz_d50,
                    daylight: Some(pcs * profile.daylight_to_xyz_d50),
                    as_shot: profile.as_shot.map(|shot| pcs * shot.camera_to_xyz_d50),
                }
            }
        }
    }
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;

    #[test]
    fn fixed_camera_white_balance_scales_inputs_not_working_primaries() {
        let transforms = CameraTransforms::from(&antitone_raw::capture::Colour::Matrix {
            to_linear_srgb: DMat3::from_cols(DVec3::Y, DVec3::Z, DVec3::X),
            daylight: Some([1.5, 1., 2.]),
            as_shot: Some([2., 1., 1.25]),
        });
        for white in [
            transforms.unity * DVec3::ONE,
            transforms.daylight.unwrap() * DVec3::new(2. / 3., 1., 0.5),
            transforms.as_shot.unwrap() * DVec3::new(0.5, 1., 0.8),
        ] {
            assert!((white - DVec3::ONE).abs().max_element() < 2e-7);
        }
    }

    #[test]
    fn d65_to_d60_preserves_neutral_and_rejects_missing_camera_matrix() {
        let neutral = srgb_to_ap1() * DVec3::ONE;
        assert!((neutral - DVec3::ONE).abs().max_element() < 2e-7);
        assert!(validate_camera_matrix(srgb_to_ap1() * DMat3::ZERO).is_err());
    }
}
