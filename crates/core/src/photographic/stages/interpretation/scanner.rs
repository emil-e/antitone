//! Invert the scanner's forward response to net Academy printing densities.
//! Neither picture statistics nor the roll's gamma balance enter the fit.

use crate::{Error, processing::Illumination};
use glam::{DMat3, DVec3};

const WHITE: [f64; 6] = [2724., 4070., 5600., 6500., 9000., 11000.];

// Three column-major blocks per light: R G B, RR GG BB, RG GB BR.
// Each column predicts three sensor densities.
const STRIDE: usize = (WHITE.len() + 1) * 27;
const FIT: &[u8; 10 * STRIDE * 8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/scan/characterization.f64"
));

#[derive(Debug, Clone)]
pub(super) struct Scanner {
    inverse: DMat3,
    twice_squares: DMat3,
    products: DMat3,
}

// Ridge fit on the inverse camera matrix. Normalizing each row removes arbitrary
// sensor gains; normalize the original columns first to avoid inverting their scale.
fn predict(matrix: DMat3) -> impl Fn(usize) -> [DMat3; 3] {
    let columns = [matrix.x_axis, matrix.y_axis, matrix.z_axis].map(|v| v / v.abs().max_element());
    let inverse = DMat3::from_cols(columns[0], columns[1], columns[2]).inverse();
    let features = [inverse.row(0), inverse.row(1), inverse.row(2)]
        .map(|row| (row / row.element_sum()).to_array());
    move |light| {
        std::array::from_fn(|block| {
            std::iter::once(&1.)
                .chain(features.iter().flatten())
                .enumerate()
                .map(|(i, feature)| {
                    let offset = i * STRIDE + light * 27 + block * 9;
                    let values = std::array::from_fn(|j| {
                        let start = (offset + j) * 8;
                        f64::from_le_bytes(FIT[start..start + 8].try_into().unwrap())
                    });
                    DMat3::from_cols_array(&values) * *feature
                })
                .sum()
        })
    }
}

impl Scanner {
    pub(super) fn new(illumination: Illumination, matrix: DMat3) -> Result<Self, Error> {
        let predict = predict(matrix);
        let [linear, squares, products] = match illumination.validate()? {
            Illumination::NarrowbandRgb {} => predict(WHITE.len()),
            Illumination::White { temperature } => {
                let t = f64::from(temperature).max(WHITE[0]);
                let lo = WHITE.partition_point(|&k| k < t).saturating_sub(1);
                let weight =
                    (t.recip() - WHITE[lo].recip()) / (WHITE[lo + 1].recip() - WHITE[lo].recip());
                let a = predict(lo);
                let b = predict(lo + 1);
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) * weight)
            }
        };

        // Precondition once: the per-pixel equation is x + Q(x) = inverse * measured.
        let invalid = Error::InvalidParameter("camera outside scan characterization range");
        if !linear.is_finite()
            || linear.determinant() <= 1e-8
            || (linear * DVec3::ONE).min_element() <= 0.
        {
            return Err(invalid);
        }
        let inverse = linear.inverse();
        let twice_squares = inverse * squares * 2.;
        let products = inverse * products;
        // A camera extrapolation can be invertible but amplify density noise enormously.
        if [inverse, twice_squares, products]
            .iter()
            .any(|m| !m.is_finite() || m.to_cols_array().iter().any(|v| v.abs() > 100.))
        {
            return Err(invalid);
        }
        Ok(Self {
            inverse,
            twice_squares,
            products,
        })
    }

    /// At clear film the quadratic terms have zero derivative, so the inverse
    /// linear term alone maps scanner density changes to printing density changes.
    #[cfg(all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(super) fn slope_at_base(&self) -> DMat3 {
        self.inverse
    }

    pub(super) fn apply(&self, measured: DVec3) -> DVec3 {
        let y = self.inverse * measured;
        let mut x = y;
        for _ in 0..4 {
            let DVec3 { x: r, y: g, z: b } = x;
            let rg = self.products.x_axis;
            let gb = self.products.y_axis;
            let br = self.products.z_axis;
            let dr = self.twice_squares.x_axis * r + rg * g + br * b;
            let dg = self.twice_squares.y_axis * g + gb * b + rg * r;
            let db = self.twice_squares.z_axis * b + br * r + gb * g;

            // Outside the fit the quadratic can fold. Evaluate the Newton tangent
            // at t = scale*x so ||DQ(t)||_F ≤ sqrt(0.7² + 1/5) < 1 and I+DQ(t)
            // stays invertible. This limits the tangent point, not the result.
            let norm = (dr.length_squared() + dg.length_squared() + db.length_squared()).sqrt();
            let excess = (norm - 0.7).max(0.);
            let scale = (1. + 5. * excess * excess).sqrt().recip();
            let derivative = DMat3::from_cols(dr, dg, db) * scale;

            // DQ(t) t = 2 Q(t), so the tangent intercept is -Q(t).
            let rhs = y + derivative * (x * (0.5 * scale));
            x = (DMat3::IDENTITY + derivative).inverse() * rhs;
        }
        x
    }

    #[cfg(feature = "gpu")]
    pub(super) fn acquisition(&self, base: DVec3) -> [glam::Vec4; 10] {
        use crate::photographic::parameters::matrix_columns;
        let [x, y, z] = matrix_columns(self.inverse);
        let [rr, gg, bb] = matrix_columns(self.twice_squares);
        let [rg, gb, br] = matrix_columns(self.products);
        [base.as_vec3().extend(0.), x, y, z, rr, gg, bb, rg, gb, br]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invertible_camera_with_no_response_to_neutral_rejects() {
        // The inverse's first row is (1, -1, 0), so its gain is undefined.
        let camera = DMat3::from_rows(DVec3::X + DVec3::Y, DVec3::Y, DVec3::Z);
        for light in [Illumination::default(), Illumination::NarrowbandRgb {}] {
            assert!(Scanner::new(light, camera).is_err());
        }
    }

    #[test]
    fn inverse_matches_independent_neutral_and_chromatic_probes() {
        // Offline training bank before coefficient packing: forward readout of
        // 1.8 net APD and converged inverse of the same chromatic sensor reading.
        let camera = DMat3::from_cols_array_2d(&[
            [0.8767175580708746, 0.3018477786064227, -0.1785653305505068],
            [-0.02715515093509285, 1.388610987488144, -0.3614556452257823],
            [0.001892225308476811, -0.15268496171037918, 1.15079274266198],
        ])
        .transpose();
        for (light, grey, probe) in [
            (
                Illumination::White { temperature: 2700 },
                [1.183699810874, 1.358529347047, 1.587625701783],
                [0.864627283186, 0.487647806136, 0.337110387711],
            ),
            (
                Illumination::White { temperature: 6000 },
                [1.171821568403, 1.445149906079, 1.686061238569],
                [0.910876415760, 0.494049872832, 0.360093542641],
            ),
            (
                Illumination::default(),
                [1.170977752089, 1.457950568561, 1.692514559601],
                [0.918311369764, 0.496238772950, 0.362546851786],
            ),
            (
                Illumination::White { temperature: 11000 },
                [1.171974600265, 1.487496583644, 1.703713499752],
                [0.936220219286, 0.502662519631, 0.365622552717],
            ),
            (
                Illumination::NarrowbandRgb {},
                [1.524392299845, 1.719301744213, 1.851162745869],
                [0.620619220649, 0.455921392187, 0.373951395121],
            ),
        ] {
            for gains in [DVec3::ONE, DVec3::new(0.7, 1., 2.)] {
                let scanner = Scanner::new(light, camera * DMat3::from_diagonal(gains)).unwrap();
                let actual = scanner.apply(DVec3::from_array(grey));
                assert!(
                    actual.abs_diff_eq(DVec3::splat(1.8), 1e-10),
                    "{light:?}: {actual}"
                );
                let actual = scanner.apply(DVec3::new(0.51, 0.44, 0.38));
                assert!(
                    actual.abs_diff_eq(DVec3::from_array(probe), 1e-10),
                    "{light:?}: {actual}"
                );
            }
        }
    }

    #[test]
    fn single_channel_density_continues_smoothly_past_the_quadratic_fold() {
        for light in [
            Illumination::White { temperature: 2700 },
            Illumination::default(),
            Illumination::NarrowbandRgb {},
        ] {
            let scanner = Scanner::new(light, DMat3::IDENTITY).unwrap();
            for channel in 0..3 {
                let mut previous = DVec3::ZERO;
                for i in 1..=3800 {
                    let mut density = DVec3::ZERO;
                    density[channel] = f64::from(i) / 100.;
                    let x = scanner.apply(density);
                    let step = x - previous;
                    assert!(
                        step[channel] > 0. && step.abs().max_element() < 0.1,
                        "{light:?}: {density} → {x}, after {previous}"
                    );
                    previous = x;
                }
            }
        }
    }
}
