//! Scalar camera response and working-light conversion.

use crate::{
    Error,
    color::AP1_TO_XYZ,
    processing::{InputInterpretation, NegativeInput, Response, negative_response_controls},
    source::validate_camera_matrix,
};
use glam::{DMat3, DVec3};
use std::f64::consts::{LN_10, PI, SQRT_2};

// Model the ISO 5800 speed point with one representative curve. A reflected
// meter calibrated at K=12.5 and an ideal on-axis lens put a metered patch at
// (pi/4)*K/S lux·s, versus sqrt(2)/S at the speed point.
const SPEED_POINT_DENSITY: f64 = 0.15 * LN_10;
const GRAY_TO_SPEED_EXPOSURE: f64 = (PI / 4.) * 12.5 / SQRT_2;
const SCENE_MIDDLE_GRAY: f64 = 0.18;

/// Validated coefficients used to prepare the GPU response.
#[derive(Debug, Clone)]
pub(crate) struct NegativeParameters {
    pub(crate) base: DVec3,
    pub(crate) gammas: DVec3,
    pub(crate) log_divisor: f64,
    pub(crate) shape: Response,
    pub(crate) tail: [[f64; 3]; 3],
}

fn response_exponent(density: f64, gamma: f64, toe: f64, shoulder: f64) -> f64 {
    toe * density / (gamma - shoulder * density / LN_10)
}

impl NegativeInput {
    pub(crate) fn parameters(self) -> Result<NegativeParameters, Error> {
        let negative = self;
        let calibration = negative.calibration;
        calibration.validate()?;
        let (shape, gammas) =
            negative_response_controls(negative.response, negative.gamma, negative.gamma_balance)?;
        let Response { toe, shoulder } = shape;
        let speed_point = response_exponent(SPEED_POINT_DENSITY, negative.gamma, toe, shoulder);
        let log_divisor =
            log_abs_expm1(speed_point) / toe + (GRAY_TO_SPEED_EXPOSURE / SCENE_MIDDLE_GRAY).ln();
        let tail = std::array::from_fn(|c| {
            // Above sixteen stops relative to unit working light, continue along
            // the tangent in camera transmission so the response is finite at zero.
            let log_numerator = toe * (log_divisor + 16. * std::f64::consts::LN_2);
            let exponent = if log_numerator > 50. {
                log_numerator
            } else {
                log_numerator.exp().ln_1p()
            };
            let h = shoulder / LN_10;
            // Invert the rational response to locate the tail before the shoulder's pole.
            let density = gammas[c] * exponent / (toe + h * exponent);
            let exponent = response_exponent(density, gammas[c], toe, shoulder);
            let value = (log_abs_expm1(exponent) / toe - log_divisor).exp();
            let denominator = gammas[c] - h * density;
            let derivative = gammas[c] / (denominator * denominator);
            [density, value, value * derivative / -(-exponent).exp_m1()]
        });
        Ok(NegativeParameters {
            base: calibration.dmin,
            gammas,
            log_divisor,
            shape,
            tail,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Inversion {
    parameters: NegativeParameters,
    luminance: Option<DVec3>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InvertedPixel {
    pub rgb: DVec3,
}

/// The input stage: source sample → scene-referred native-camera positive.
/// Everything after this is grading and is blind to which stage ran.
#[derive(Debug, Clone)]
enum Interpretation {
    Negative(Box<Inversion>),
    Digital,
}

impl Interpretation {
    fn interpret(&self, scan: DVec3) -> Result<InvertedPixel, Error> {
        match self {
            Self::Negative(inversion) => inversion.apply(scan),
            // A digital source is already a scene-referred positive; no polarity
            // flip or film response.
            Self::Digital => {
                for c in 0..3 {
                    if !scan[c].is_finite() {
                        return Err(Error::NonFinitePixel { channel: c });
                    }
                }
                Ok(InvertedPixel { rgb: scan })
            }
        }
    }
}

impl Inversion {
    pub fn new(negative: impl Into<NegativeInput>) -> Result<Self, Error> {
        Ok(Self {
            parameters: negative.into().parameters()?,
            luminance: None,
        })
    }

    fn for_camera(negative: NegativeInput, camera_to_ap1: DMat3) -> Result<Self, Error> {
        let mut inversion = Self::new(negative)?;
        inversion.luminance = Some(camera_luminance(camera_to_ap1));
        Ok(inversion)
    }

    /// Input light, calibration and output are native-camera RGB.
    pub fn apply(&self, scan: DVec3) -> Result<InvertedPixel, Error> {
        let mut rgb = DVec3::ZERO;
        let parameters = &self.parameters;
        let Response { toe, shoulder } = parameters.shape;
        for c in 0..3 {
            if !scan[c].is_finite() {
                return Err(Error::NonFinitePixel { channel: c });
            }
            let [join, value, slope] = parameters.tail[c];
            if scan[c] <= 0. {
                rgb[c] = value + slope;
                continue;
            }
            let l = log_ratio(parameters.base[c], scan[c]);
            if l >= join {
                rgb[c] = value + slope * (1. - (join - l).exp());
                continue;
            }
            let exponent = response_exponent(l, parameters.gammas[c], toe, shoulder);
            rgb[c] = if exponent == 0. {
                0.
            } else {
                // The signed response retains film-base noise and reference overshoots.
                exponent.signum() * (log_abs_expm1(exponent) / toe - parameters.log_divisor).exp()
            };
            if !rgb[c].is_finite() {
                return Err(Error::NumericalOverflow);
            }
        }
        if let Some(luminance) = self.luminance
            && luminance.dot(rgb) <= 0.
        {
            rgb = DVec3::ZERO;
        }
        Ok(InvertedPixel { rgb })
    }
}

pub(super) fn camera_luminance(camera_to_ap1: DMat3) -> DVec3 {
    let weights = camera_to_ap1.transpose() * AP1_TO_XYZ.row(1);
    // Only the sign is used. Unit peak weights also avoid overflow in the GPU dot product.
    let peak = weights.abs().max_element();
    weights.map(|weight| weight / peak)
}

/// Input interpretation and conversion to the working positive, before photographic grading.
#[derive(Debug, Clone)]
pub struct InputPipeline {
    interpretation: Interpretation,
    camera_to_working: DMat3,
}

impl InputPipeline {
    pub fn new(
        input: impl Into<InputInterpretation>,
        camera_to_working: DMat3,
    ) -> Result<Self, Error> {
        validate_camera_matrix(camera_to_working)?;
        let interpretation = match input.into() {
            InputInterpretation::Digital => Interpretation::Digital,
            input @ crate::processing::InputInterpretation::Film(
                crate::processing::FilmInterpretation::Negative { .. },
            ) => {
                let negative = input.negative_input().ok_or(Error::InvalidCalibration {
                    channel: 0,
                    reason: "measure Dmin",
                })?;
                Interpretation::Negative(Box::new(Inversion::for_camera(
                    negative,
                    camera_to_working,
                )?))
            }
        };
        Ok(Self {
            interpretation,
            camera_to_working,
        })
    }

    pub fn apply(&self, scan: DVec3) -> Result<InvertedPixel, Error> {
        let mut pixel = self.interpretation.interpret(scan)?;
        pixel.rgb = self.camera_to_working * pixel.rgb;
        if !pixel.rgb.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        Ok(pixel)
    }
}

fn log_abs_expm1(a: f64) -> f64 {
    if a > 0.0 {
        a + (-(-a).exp_m1()).ln()
    } else {
        (-a.exp_m1()).ln()
    }
}

pub fn log_ratio(a: f64, b: f64) -> f64 {
    let relative = (a - b) / b;
    if relative.abs() < 0.5 {
        relative.ln_1p()
    } else {
        a.ln() - b.ln()
    }
}
