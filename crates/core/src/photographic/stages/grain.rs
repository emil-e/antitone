//! Source-anchored grain spectrum, independent of photographic processing and other effects.

/// Rows mix three independent fields into AP1 red, green and blue at one spatial scale.
#[derive(Debug, Clone, Copy)]
pub struct GrainBasis {
    pub sigma: f64,
    pub factor: [[f64; 3]; 3],
}

#[cfg(feature = "gpu")]
pub(crate) mod operation;
mod settings;
pub use settings::{
    DEFAULT_AMOUNT, DEFAULT_COLOUR, DEFAULT_IMAGE_SIGMA, DEFAULT_SIZE, GRAIN_SCALE, GrainPreset,
    GrainResponse, GrainSettings, MAX_AMOUNT, MAX_COLOUR, MAX_SIZE, MIN_AMOUNT, MIN_COLOUR,
    MIN_SIZE, MTF_SIGMA,
};

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod numerical_tests;

/// Fitted to fractional RGB covariance in smooth 35 mm scan patches after subtracting
/// estimated camera noise. The green rows set the reference spectrum for Amount.
pub const GRAIN_BASIS: [GrainBasis; 2] = [
    GrainBasis {
        sigma: 0.24,
        factor: [
            [0.6705164246, 0.4274080724, 0.2411803163],
            [0.6619305266, 0.4772988068, -0.2357789247],
            [0.9462873342, -0.0467748874, 0.0553390745],
        ],
    },
    GrainBasis {
        sigma: 0.68,
        factor: [
            [-0.3698687420, 0.3469407446, 0.0529891556],
            [-0.5838512039, 0.0504305084, -0.3754140180],
            [0.3963408995, 0.6815242246, -0.5658996697],
        ],
    },
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrainParameters {
    pub grain_size: f64,
    pub amplitude: f64,
    pub colour: f64,
}

impl std::hash::Hash for GrainParameters {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for value in [self.grain_size, self.amplitude, self.colour] {
            crate::float_hash::f64(value, state);
        }
    }
}

impl GrainParameters {
    pub fn support(self, _pitch: [f64; 2]) -> crate::processing_support::Support {
        crate::processing_support::Support::NONE
    }
}
#[cfg(any(test, feature = "gpu"))]
impl GrainParameters {
    fn reference_power() -> f64 {
        GRAIN_BASIS
            .iter()
            // Normalize the continuous field, before any native/view pixel integration.
            .map(|basis| basis.factor[1].iter().map(|v| v * v).sum::<f64>())
            .sum()
    }

    pub(crate) fn colour_row(self, basis: GrainBasis, channel: usize) -> [f64; 3] {
        // The midpoint reproduces the fitted scan covariance; the upper half increases chroma.
        let colour = 2. * self.colour;
        std::array::from_fn(|i| {
            colour * basis.factor[channel][i] + (1. - colour) * basis.factor[1][i]
        })
    }

    pub(crate) fn covariance(self, footprint: f64) -> [[f64; 3]; 3] {
        let footprint = footprint.max(1.);
        let reference = Self::reference_power();
        let mut covariance = [[0.; 3]; 3];
        for basis in GRAIN_BASIS {
            let variance = (basis.sigma * self.grain_size).powi(2);
            let power = variance / (variance + footprint * footprint / 12.) / reference;
            let rows: [[f64; 3]; 3] = std::array::from_fn(|c| self.colour_row(basis, c));
            for r in 0..3 {
                for c in 0..3 {
                    covariance[r][c] +=
                        power * (0..3).map(|i| rows[r][i] * rows[c][i]).sum::<f64>();
                }
            }
        }
        covariance
    }

    pub(crate) fn channel_variance(self, footprint: f64) -> [f64; 3] {
        let covariance = self.covariance(footprint);
        std::array::from_fn(|c| covariance[c][c])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_integration_attenuates_intrinsic_green_contrast() {
        // Gaussian PSD integrated against the Gaussian aperture, divided by point-field
        // green power. Values are independent of the production covariance evaluator.
        for (scale, expected) in [
            (0.3, 0.16881786211226144),
            (1., 0.5848674913191082),
            (2., 0.823751868185381),
            (3.5, 0.9309745498835328),
        ] {
            let model = GrainParameters {
                grain_size: scale,
                amplitude: 0.055,
                colour: 0.5,
            };
            assert!((model.channel_variance(1.)[1] - expected).abs() < 1e-12);
            assert!(model.channel_variance(4.)[1] < expected);
            assert_eq!(
                model.channel_variance(0.25),
                model.channel_variance(1.),
                "magnification retains original-pixel integration"
            );
        }
    }

    #[test]
    fn fixed_frame_footprint_covariance_is_independent_of_native_resolution() {
        for size in [MIN_SIZE, DEFAULT_SIZE, MAX_SIZE] {
            for colour in [0., 0.5, 1.] {
                for output in [128, 512, 2048] {
                    let mut reference = None;
                    for native in [2048, 3000, 4096, 5500, 8192] {
                        let model = GrainSettings {
                            enabled: true,
                            size,
                            colour,
                            ..Default::default()
                        }
                        .parameters([native; 2])
                        .unwrap()
                        .unwrap();
                        let covariance = model.covariance(f64::from(native) / f64::from(output));
                        if let Some(expected) = reference {
                            let expected: [[f64; 3]; 3] = expected;
                            for r in 0..3 {
                                for c in 0..3 {
                                    assert!(
                                        (covariance[r][c] - expected[r][c]).abs()
                                            < 1e-12 * expected[r][c].abs().max(1e-12),
                                        "size={size}, colour={colour}, output={output}, native={native}, ({r},{c})"
                                    );
                                }
                            }
                        } else {
                            reference = Some(covariance);
                        }
                    }
                }
            }
        }
    }
}
