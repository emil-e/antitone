//! Film density, response coefficients and scalar measurements.

use super::scanner::Scanner;
use crate::{
    Error,
    capture::validate_camera_matrix,
    color::{Balance, ap1_to_cones, opponent_coordinates},
    processing::{
        Calibration, Characteristic, Illumination, InputInterpretation, NegativeKind,
        characteristic::{Curve, MIDDLE_GREY, Reference},
        film_basis::{K_DENSITY, K_TO_AP1},
    },
};
use glam::{DMat3, DVec3};
use std::f64::consts::LN_10;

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

    fn colour_positive(self, corrected: DVec3, slopes: DVec3) -> DVec3 {
        let records = (K_DENSITY * (corrected / slopes)).max(DVec3::ZERO);
        K_TO_AP1 * records.map(|d| self.exposure(d))
    }

    fn exposure(self, density: f64) -> f64 {
        if density >= self.join {
            return Self::TAIL_VALUE - self.slope * ((self.join - density) * LN_10).exp_m1();
        }
        self.curve.exposure(density)
    }
}

/// Preserve the colour of the reference negative's metered grey after Film WB.
/// The equal scanner densities are fixed before balance, even as the curve changes.
pub fn gamma_pivot_wb(
    before: (Characteristic, Balance),
    after: (Characteristic, Balance),
    wb: Balance,
) -> Result<Balance, Error> {
    // At equal slopes, changing the common curve changes only the patch's brightness.
    if before == after || (before.1 == Balance::default() && after.1 == Balance::default()) {
        return Ok(wb);
    }

    let grey = DVec3::splat(Reference::COLOUR.curve().density(MIDDLE_GREY));
    let colour = |(curve, balance): (Characteristic, Balance)| {
        let inversion = Inversion::new(Reference::COLOUR.with_shape(curve.validate()?));
        let positive = inversion.colour_positive(grey, balance.offsets()?.exp());
        let cones = ap1_to_cones() * positive;
        if !cones.is_finite() || cones.min_element() <= 0. {
            return Err(Error::UnusableSample(
                "gamma pivot has undefined colour at these settings",
            ));
        }
        Ok(opponent_coordinates(cones.ln()))
    };
    let correction = colour(before)? - colour(after)?;
    let wb = wb.effective_film();
    Balance {
        warmth: wb.warmth + correction.x,
        tint: wb.tint + correction.y,
    }
    .validate_film_wb()
    .map_err(|_| Error::UnusableSample("gamma pivot compensation exceeds the Film WB range"))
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
                inversion.colour_positive(corrected, *slopes)
            }
        };
        if !rgb.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        Ok(InvertedPixel { rgb })
    }
}
