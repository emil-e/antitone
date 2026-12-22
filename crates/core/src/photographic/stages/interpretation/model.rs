//! Film density, response coefficients and scalar measurements.

use super::scanner::Scanner;
use crate::{
    Error,
    processing::{
        Calibration, Illumination, InputInterpretation, NegativeKind,
        characteristic::{Curve, Reference},
    },
    source::validate_camera_matrix,
};
use glam::{DMat3, DVec3};
use std::f64::consts::LN_10;

// The still-film fit pairs the density basis of the three records with the
// linear transform from their independent exposures to AP1.
pub(super) const K_DENSITY: DMat3 = DMat3::from_cols(
    DVec3::new(0.755262436540, 0.070687164205, 0.087060952176),
    DVec3::new(0.211843677639, 0.941641958692, 0.152757013177),
    DVec3::new(0.032893885821, -0.012329122897, 0.760182034646),
);
pub(super) const K_TO_AP1: DMat3 = DMat3::from_cols(
    DVec3::new(0.978322306662, 0.093509193624, 0.027558107403),
    DVec3::new(0.006519741918, 0.915666496029, 0.049209006107),
    DVec3::new(0.015160100580, -0.009174692846, 0.923222909375),
);

/// Extend the material curve in transmission before its inverse reaches a pole.
#[derive(Debug, Clone, Copy)]
pub(super) struct Inversion {
    pub curve: Curve,
    pub join: f64,
    pub slope: f64,
}

impl Inversion {
    pub const TAIL_VALUE: f64 = 65536.;

    fn new(curve: Curve) -> Self {
        let join = curve.density(Self::TAIL_VALUE);
        let shape = curve.shape;
        let denominator = shape.gamma - shape.shoulder * join;
        let z = shape.toe * (curve.log_divisor + Self::TAIL_VALUE.ln());
        let slope = Self::TAIL_VALUE * shape.gamma * (1. + (-z).exp()) / denominator.powi(2);
        Self { curve, join, slope }
    }

    fn exposure(self, density: f64) -> f64 {
        if density >= self.join {
            return Self::TAIL_VALUE - self.slope * ((self.join - density) * LN_10).exp_m1();
        }
        self.curve.exposure(density)
    }
}

fn density(scan: f64, base: f64) -> f64 {
    if scan <= 0. {
        return 38.;
    }
    if scan >= base {
        return 0.;
    }
    let relative = (base - scan) / scan;
    (relative.ln_1p() / LN_10).min(38.)
}

fn measured(scan: DVec3, calibration: Calibration) -> DVec3 {
    DVec3::from_array(std::array::from_fn(|c| {
        density(scan[c], calibration.dmin[c])
    }))
}

fn check_sample(scan: DVec3) -> Result<(), Error> {
    for (channel, light) in scan.to_array().into_iter().enumerate() {
        if !light.is_finite() {
            return Err(Error::NonFinitePixel { channel });
        }
    }
    Ok(())
}

/// Scanner-corrected colour densities of a camera-light measurement, before
/// applying the roll's gamma balance or separating the film records.
pub fn corrected_densities(
    camera: DVec3,
    calibration: Calibration,
    illumination: Illumination,
    camera_to_ap1: DMat3,
) -> Result<DVec3, Error> {
    check_sample(camera)?;
    validate_camera_matrix(camera_to_ap1)?;
    let scanner = Scanner::new(illumination, camera_to_ap1)?;
    Ok(scanner.apply(measured(camera, calibration.validate()?)))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InvertedPixel {
    pub rgb: DVec3,
}

#[derive(Debug, Clone)]
pub(super) enum Conversion {
    Digital(DMat3),
    BlackAndWhite {
        calibration: Calibration,
        inversion: Inversion,
    },
    Colour {
        calibration: Calibration,
        #[cfg(feature = "gpu")]
        illumination: Illumination,
        scanner: Box<Scanner>,
        slopes: DVec3,
        inversion: Inversion,
    },
}

impl Conversion {
    pub(super) fn new(input: InputInterpretation, camera_to_ap1: DMat3) -> Result<Self, Error> {
        if !input.is_black_and_white() {
            validate_camera_matrix(camera_to_ap1)?;
        }
        let InputInterpretation::Negative(negative) = input else {
            return Ok(Self::Digital(camera_to_ap1));
        };
        let calibration = negative
            .calibration
            .ok_or(Error::InvalidCalibration {
                channel: 0,
                reason: "measure Dmin",
            })?
            .validate()?;
        let shape = negative.characteristic.validate()?;
        Ok(match negative.kind {
            NegativeKind::BlackAndWhite => Self::BlackAndWhite {
                calibration,
                inversion: Inversion::new(Reference::BLACK_AND_WHITE.with_shape(shape)),
            },
            NegativeKind::Colour {
                illumination,
                gamma_balance,
            } => Self::Colour {
                calibration,
                #[cfg(feature = "gpu")]
                illumination,
                scanner: Box::new(Scanner::new(illumination, camera_to_ap1)?),
                slopes: gamma_balance.offsets()?.exp(),
                inversion: Inversion::new(Reference::COLOUR.with_shape(shape)),
            },
        })
    }
}

/// Input interpretation to the ungraded, signed AP1 positive.
#[derive(Debug, Clone)]
pub struct InputPipeline(Conversion);

impl InputPipeline {
    pub fn new(input: impl Into<InputInterpretation>, camera_to_ap1: DMat3) -> Result<Self, Error> {
        Ok(Self(Conversion::new(input.into(), camera_to_ap1)?))
    }

    pub fn apply(&self, scan: DVec3) -> Result<InvertedPixel, Error> {
        check_sample(scan)?;
        let rgb = match &self.0 {
            Conversion::Digital(matrix) => *matrix * scan,
            Conversion::BlackAndWhite {
                calibration,
                inversion,
            } => {
                let base = calibration.dmin;
                // Combine the measured light, not the three logarithms.
                let d = if scan.abs().max_element().max(base.max_element()) > f64::MAX / 4. {
                    density((scan * 0.25).element_sum(), (base * 0.25).element_sum())
                } else {
                    density(scan.element_sum(), base.element_sum())
                };
                DVec3::splat(inversion.exposure(d))
            }
            Conversion::Colour {
                calibration,
                scanner,
                slopes,
                inversion,
                ..
            } => {
                let corrected = scanner.apply(measured(scan, *calibration));
                let records = (K_DENSITY * (corrected / *slopes)).max(DVec3::ZERO);
                K_TO_AP1 * records.map(|d| inversion.exposure(d))
            }
        };
        if !rgb.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        Ok(InvertedPixel { rgb })
    }
}
