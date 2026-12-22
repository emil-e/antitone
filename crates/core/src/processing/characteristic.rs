//! A material's default inversion and reference negative share both shape and speed.
use super::Characteristic;
use std::f64::consts::{LN_10, PI, SQRT_2};

pub const DEFAULT_GAMMA: f64 = 0.60;
pub const BW_GAMMA: f64 = 0.65;
pub const DEFAULT_TOE: f64 = 2.5;

const METER_CONSTANT: f64 = 12.5;
pub(crate) const MIDDLE_GREY: f64 = 0.18;

#[derive(Clone, Copy)]
pub(crate) struct Reference {
    pub shape: Characteristic,
    speed_density: f64,
    // Exposure in lux seconds at the speed point, multiplied by film speed S.
    speed_exposure: f64,
}

impl Reference {
    pub const COLOUR: Self = Self {
        shape: Characteristic {
            gamma: DEFAULT_GAMMA,
            toe: DEFAULT_TOE,
            shoulder: 0.,
        },
        speed_density: 0.15,
        speed_exposure: SQRT_2,
    };
    pub const BLACK_AND_WHITE: Self = Self {
        shape: Characteristic {
            gamma: BW_GAMMA,
            toe: DEFAULT_TOE,
            shoulder: 0.,
        },
        speed_density: 0.10,
        speed_exposure: 0.8,
    };

    #[cfg(any(feature = "project", test))]
    pub fn curve(self) -> Curve {
        self.with_shape(self.shape)
    }

    pub fn with_shape(self, shape: Characteristic) -> Curve {
        // A reflected meter and ideal on-axis lens place grey at (pi/4)*K/S.
        // Re-anchor authored shapes at the material's speed point, not at grey.
        let grey_to_speed = (PI / 4.) * METER_CONSTANT / self.speed_exposure;
        let speed = exponent(shape, self.speed_density);
        let log_divisor = speed.exp_m1().ln() / shape.toe + (grey_to_speed / MIDDLE_GREY).ln();
        Curve { shape, log_divisor }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Curve {
    pub shape: Characteristic,
    pub log_divisor: f64,
}

fn exponent(shape: Characteristic, density: f64) -> f64 {
    shape.toe * LN_10 * density / (shape.gamma - shape.shoulder * density)
}

impl Curve {
    /// Base-10 optical density above film base. Signed AP1 remains intact upstream.
    pub fn density(self, exposure: f64) -> f64 {
        if exposure <= 0. {
            return 0.;
        }
        let Characteristic {
            gamma,
            toe,
            shoulder,
        } = self.shape;
        let z = toe * (exposure.ln() + self.log_divisor);
        let q = z.max(0.) + (-z.abs()).exp().ln_1p();
        gamma * q / (toe * LN_10 + shoulder * q)
    }

    /// Inverse on the analytic branch, before the scan's highlight continuation.
    pub fn exposure(self, density: f64) -> f64 {
        if density == 0. {
            return 0.;
        }
        let q = exponent(self.shape, density);
        (q.exp_m1().ln() / self.shape.toe - self.log_divisor).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_authoring_uses_the_same_materials_and_meter() {
        let definition: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../assets/looks/reference-negative.json"
        ))
        .unwrap();
        assert_eq!(definition["meter_constant"], METER_CONSTANT);
        for (key, material) in [
            ("colour", Reference::COLOUR),
            ("black_and_white", Reference::BLACK_AND_WHITE),
        ] {
            let profile = &definition[key];
            assert_eq!(profile["gamma"], material.shape.gamma);
            assert_eq!(profile["toe"], material.shape.toe);
            assert_eq!(material.shape.shoulder, 0.);
            assert_eq!(profile["speed_density"], material.speed_density);
            assert_eq!(profile["speed_exposure"], material.speed_exposure);
        }
    }

    #[test]
    fn default_inversion_recovers_reference_record_exposures() {
        for reference in [Reference::COLOUR, Reference::BLACK_AND_WHITE] {
            let c = reference.curve();
            for stops in -24..=24 {
                let signal = MIDDLE_GREY * 2_f64.powf(stops as f64 / 2.);
                assert!((c.exposure(c.density(signal)) / signal - 1.).abs() < 1e-14);
            }
        }
    }

    #[test]
    fn black_toe_and_straight_line_have_independent_analytic_controls() {
        for (reference, knee) in [
            (Reference::COLOUR, 0.01624834277455557),
            (Reference::BLACK_AND_WHITE, 0.01273216471357697),
        ] {
            let c = reference.curve();
            let Characteristic { gamma, toe, .. } = c.shape;
            assert_eq!(c.density(0.), 0.);
            assert_eq!(c.density(-1.), 0.);
            assert!((c.density(knee) - gamma / toe * 2_f64.log10()).abs() < 1e-15);
            let a = c.density(knee * 1e6);
            let b = c.density(knee * 1e7);
            assert!((b - a - gamma).abs() < 2e-15);
            let values = [-1., 0., 1e-100, 1e-12, knee, MIDDLE_GREY, 1., 1024., 1e100];
            let density = values.map(|x| c.density(x));
            assert!(density.iter().all(|x| x.is_finite()));
            assert!(density.windows(2).all(|v| v[0] <= v[1]));
        }
    }
}
