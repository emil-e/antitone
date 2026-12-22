//! Estimate an inverse for the scan, not for each picture's colour distribution.
//! The fit predicts both how a scanner mixes dye densities and how a representative
//! neutral ramp reads under that light. Authored gamma balance follows this stage.

use crate::{Error, processing::Illumination};
use glam::{DMat3, DVec2, DVec3};
use std::f64::consts::SQRT_2;

const WHITE: [f64; 6] = [2724., 4070., 5600., 6500., 9000., 11000.];
const RGB: usize = WHITE.len() * 45;
const NEUTRAL: usize = RGB + 9;
const STRIDE: usize = NEUTRAL + (WHITE.len() + 1) * 3;
const FIT: &[u8; 10 * STRIDE * 8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/scan/characterization.f64"
));

#[derive(Debug, Clone)]
pub(super) struct Scanner {
    linear: DMat3,
    bend: DMat3,
    rate_squared: f64,
}

// Ridge fit on the inverse camera matrix. Normalizing each row removes arbitrary
// sensor gains; normalize the original columns first to avoid inverting their scale.
fn predict(matrix: DMat3) -> impl Fn(usize) -> DVec3 {
    let columns = [matrix.x_axis, matrix.y_axis, matrix.z_axis].map(|v| v / v.abs().max_element());
    let inverse = DMat3::from_cols(columns[0], columns[1], columns[2]).inverse();
    let features = [inverse.row(0), inverse.row(1), inverse.row(2)]
        .map(|row| (row / row.element_sum()).to_array());
    move |column| {
        std::iter::once(&1.)
            .chain(features.iter().flatten())
            .enumerate()
            .map(|(i, feature)| {
                let offset = (i * STRIDE + column) * 8;
                let values = std::array::from_fn(|j| {
                    let start = offset + j * 8;
                    f64::from_le_bytes(FIT[start..start + 8].try_into().unwrap())
                });
                DVec3::from_array(values) * *feature
            })
            .sum()
    }
}

/// The quadratic forward fit uses squares followed by RG, GB and BR products.
fn tangent(f: &[DVec3], v: DVec3) -> DMat3 {
    let [r, g, b] = v.to_array();
    DMat3::from_cols(
        f[0] + f[3] * (2. * r) + f[6] * g + f[8] * b,
        f[1] + f[4] * (2. * g) + f[6] * r + f[7] * b,
        f[2] + f[5] * (2. * b) + f[7] * g + f[8] * r,
    )
}

fn forward(f: &[DVec3], v: DVec3) -> DVec3 {
    tangent(f, v * 0.5) * v
}

fn local_inverse(f: &[DVec3], relative: DVec3) -> DMat3 {
    // Refine the inverse tangent at the calibrated neutral, not at each pixel.
    let center = DVec3::splat(0.8);
    let target = center * relative;
    let initial = tangent(f, center).inverse();
    let mut inverse = initial;
    let mut y = center + initial * (target - forward(f, center));
    for _ in 0..2 {
        inverse += initial * (DMat3::IDENTITY - tangent(f, y) * inverse);
        y += initial * (target - forward(f, y));
    }
    inverse
}

fn quadratic(v: DVec3) -> DVec3 {
    let x = v.x - v.y;
    let y = v.z - v.y;
    DVec3::new(x * x, x * y, y * y)
}

// Squared operator norm of the chromatic Hessian, in an orthonormal basis
// perpendicular to the neutral axis. Sets the extrapolation scale of the bend.
fn rate_squared(bend: DMat3) -> f64 {
    let u = DVec3::new(1., -1., 0.) / SQRT_2;
    let v = DVec3::new(1., 1., -2.) / 6_f64.sqrt();
    let project = |q| {
        let d = bend * quadratic(q);
        DVec2::new(u.dot(d), v.dot(d))
    };
    let a = project(u);
    let b = project(v);
    let c = project(u + v) - a - b;
    let diagonal = 4. * (a * a + b * b) + 2. * c * c;
    let cross = 4. * (a.x * a.y + b.x * b.y) + 2. * c.x * c.y;
    (diagonal.x + diagonal.y + (diagonal.x - diagonal.y).hypot(2. * cross)) * 0.5
}

impl Scanner {
    pub(super) fn new(illumination: Illumination, matrix: DMat3) -> Result<Self, Error> {
        let predict = predict(matrix);
        // Each stored Jacobian row is one sensor channel's response to the three
        // reference records. Only the polynomial and bend store output triples.
        let (forward, white, neutral, nominal) = match illumination.validate()? {
            Illumination::NarrowbandRgb {} => {
                let forward =
                    DMat3::from_cols(predict(RGB), predict(RGB + 3), predict(RGB + 6)).transpose();
                (forward, None, predict(NEUTRAL + WHITE.len() * 3), 0.60)
            }
            Illumination::White { temperature } => {
                let t = f64::from(temperature).max(WHITE[0]);
                let lo = WHITE.partition_point(|&k| k < t).saturating_sub(1);
                let weight =
                    (t.recip() - WHITE[lo].recip()) / (WHITE[lo + 1].recip() - WHITE[lo].recip());
                let interpolate = |start, step| {
                    let index = start + step * lo;
                    predict(index).lerp(predict(index + step), weight)
                };
                let w: [DVec3; 15] = std::array::from_fn(|i| interpolate(3 * i, 45));
                (
                    DMat3::from_cols(w[0], w[1], w[2]).transpose(),
                    Some(w),
                    interpolate(NEUTRAL, 3),
                    0.50,
                )
            }
        };
        let invalid = Error::InvalidParameter("camera outside scan characterization range");
        if !forward.is_finite() || forward.determinant() <= 1e-8 || neutral.min_element() <= 0. {
            return Err(invalid);
        }
        let p = forward.inverse();
        // Preserve the measured channel ratios while compensating for broadband
        // contrast loss. Clamp the projection for a stable local fit, then restore
        // the intended neutral axis with a diagonal scaling of measured densities.
        let slopes = neutral * (nominal / (neutral.x * neutral.y * neutral.z).cbrt());
        let projected = (p * slopes).clamp(DVec3::splat(0.25), DVec3::splat(1.15));
        let fitted = forward * projected;
        let scale = DMat3::from_diagonal(0.60 / projected);
        let calibrated = scale * p;
        let (linear, bend) = if let Some(w) = white {
            let relative = fitted / 0.60;
            let inverse = local_inverse(&w[3..12], relative);
            let map = |z: DVec3| {
                let neutral = (calibrated * z).element_sum() / 3.;
                DVec3::splat(neutral) + scale * inverse * (z - relative * neutral)
            };
            (
                DMat3::from_cols(map(DVec3::X), map(DVec3::Y), map(DVec3::Z)),
                DMat3::from_cols(w[12], w[13], w[14]),
            )
        } else {
            (calibrated, DMat3::ZERO)
        };
        let linear = linear * DMat3::from_diagonal(fitted / slopes);
        let rate_squared = rate_squared(bend);
        if !linear.is_finite()
            || linear.determinant() <= 0.
            || fitted.min_element() <= 0.
            || linear.to_cols_array().iter().any(|v| v.abs() > 100.)
            || !rate_squared.is_finite()
            || rate_squared > 100.
        {
            return Err(invalid);
        }

        Ok(Self {
            linear,
            bend,
            rate_squared,
        })
    }

    pub(super) fn apply(&self, measured: DVec3) -> DVec3 {
        let q = self.linear * measured;
        let chroma = q - DVec3::splat(q.element_sum() / 3.);
        let r2 = self.rate_squared * chroma.length_squared();
        q + self.bend * quadratic(q) / (1. + r2 * r2).sqrt().sqrt()
    }

    #[cfg(feature = "gpu")]
    pub(super) fn acquisition(&self, base: DVec3) -> [glam::Vec4; 7] {
        use crate::photographic::parameters::matrix_columns;
        let [mut x, y, z] = matrix_columns(self.linear);
        x.w = self.rate_squared as f32;
        let [a, b, c] = matrix_columns(self.bend);
        [base.as_vec3().extend(0.), x, y, z, a, b, c]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_matches_independent_neutral_ramps_and_chromatic_probes() {
        // Double-precision simulated neutral fits and reference inverse, evaluated
        // directly from the training bank for this camera, before coefficient packing.
        let camera = DMat3::from_cols_array_2d(&[
            [0.8767175580708746, 0.3018477786064227, -0.1785653305505068],
            [-0.02715515093509285, 1.388610987488144, -0.3614556452257823],
            [0.001892225308476811, -0.15268496171037918, 1.15079274266198],
        ])
        .transpose();
        for (light, ramp, probe) in [
            (
                Illumination::White { temperature: 2700 },
                [0.440528426808, 0.503007622197, 0.564107025752],
                [0.790100057660, 0.470703825623, 0.321277242284],
            ),
            (
                Illumination::default(),
                [0.423742236767, 0.511884068478, 0.576284110455],
                [0.854504820108, 0.504999428724, 0.355625218957],
            ),
            (
                Illumination::White { temperature: 11000 },
                [0.421407948555, 0.515273625051, 0.575664405447],
                [0.873936200185, 0.516025737232, 0.362457757369],
            ),
            (
                Illumination::NarrowbandRgb {},
                [0.560111029863, 0.596485747143, 0.646516413964],
                [0.549564980107, 0.447762273081, 0.354879356687],
            ),
        ] {
            for gains in [DVec3::ONE, DVec3::new(0.7, 1., 2.)] {
                let scanner = Scanner::new(light, camera * DMat3::from_diagonal(gains)).unwrap();
                for exposure in [0., 0.25, 1., 3.] {
                    let actual = scanner.apply(DVec3::from_array(ramp) * exposure);
                    assert!(
                        actual.abs_diff_eq(DVec3::splat(0.6 * exposure), 1e-10),
                        "{light:?}: {actual}"
                    );
                }
                let actual = scanner.apply(DVec3::new(0.51, 0.44, 0.38));
                assert!(
                    actual.abs_diff_eq(DVec3::from_array(probe), 1e-10),
                    "{light:?}: {actual}"
                );
            }
        }
    }
}
