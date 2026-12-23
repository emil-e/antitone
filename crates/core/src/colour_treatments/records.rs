//! Rebuild balanced reference-negative density before the receiver observes it.
use crate::processing::{
    characteristic::{Curve, MIDDLE_GREY, Reference},
    film_basis::{K_DENSITY, K_TO_AP1},
};
use glam::{DMat3, DVec3};

pub(super) struct Build {
    to_records: DMat3,
    to_balanced: DMat3,
    curve: Curve,
    grey_density: f64,
}

impl Build {
    pub(super) fn paper() -> Self {
        Self::new(MIDDLE_GREY)
    }

    pub(super) fn scanner(grey: f64) -> Self {
        // Frontier defines its own exact neutral trajectory. Remove the small
        // fitted white residuals on both sides of the nonlinear characteristic.
        let mut build = Self::new(grey);
        let unit_white = |m: DMat3| DMat3::from_diagonal((m * DVec3::ONE).recip()) * m;
        build.to_records = unit_white(build.to_records);
        build.to_balanced = unit_white(build.to_balanced);
        build
    }

    fn new(grey: f64) -> Self {
        let curve = Reference::COLOUR.curve();
        Self {
            to_records: K_TO_AP1.inverse(),
            to_balanced: K_DENSITY.inverse(),
            curve,
            grey_density: curve.density(grey),
        }
    }

    pub(super) fn records(&self, ap1: DVec3) -> DVec3 {
        protect(self.to_records * ap1)
    }

    pub(super) fn density_offset(&self, ap1: DVec3) -> DVec3 {
        let density = self
            .records(ap1)
            .map(|v| self.curve.density(v) - self.grey_density);
        self.to_balanced * density
    }
}

fn protect(records: DVec3) -> DVec3 {
    let peak = records.max_element();
    if peak <= 0. {
        return DVec3::ZERO;
    }
    // A reciprocal continuation of unit slope at 6% of peak. Only weak
    // records move; even a signed input can retain two strong records.
    let knee = 0.06 * peak;
    records.map(|v| {
        if v < knee {
            knee * (knee / (2. * knee - v))
        } else {
            v
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ungraded_records_recover_balanced_density_on_the_analytic_branch() {
        let curve = Reference::COLOUR.curve();
        let grey = curve.density(MIDDLE_GREY);
        for balanced in [
            DVec3::new(0.08, 0.13, 0.21),
            DVec3::new(0.54, 0.82, 0.95),
            DVec3::new(1.38, 1.03, 0.94),
        ] {
            let exposures = (K_DENSITY * balanced).map(|d| curve.exposure(d));
            assert!(exposures.min_element() > 0.06 * exposures.max_element());
            let ap1 = K_TO_AP1 * exposures;
            let expected = balanced - DVec3::splat(grey);
            let restored = Build::paper().density_offset(ap1);
            assert!((restored - expected).abs().max_element() < 1e-12);

            // Unit-white normalization changes the recovered exposure by
            // about 1e-5 relative, at most 4e-6 OD on the straight line.
            let scanner = Build::scanner(MIDDLE_GREY).density_offset(ap1);
            assert!((scanner - expected).abs().max_element() < 4e-6);
        }
    }

    #[test]
    fn shoulder_is_per_record_homogeneous_and_tangent_at_six_percent() {
        let v = DVec3::new(1., -0.06, 0.);
        let expected = DVec3::new(1., 0.02, 0.03);
        for scale in [1e-100, 1., 1e100] {
            assert!((protect(scale * v) / scale - expected).length() < 1e-15);
        }
        let strong = DVec3::new(1., 0.06, 0.6);
        assert_eq!(protect(strong), strong);
        let step = 1e-8;
        let left = protect(strong - step * DVec3::Y);
        assert!(((strong.y - left.y) / step - 1.).abs() < 1e-6);
        assert_eq!(left.z, strong.z);
        assert_eq!(protect(DVec3::new(-1., 0., -0.03)), DVec3::ZERO);
    }
}
