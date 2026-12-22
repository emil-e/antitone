//! Adjusted Academy exposure records for positive-input colour reproduction.
use glam::{DMat3, DVec3};

// Negative components in the independent film-record directions were removed
// and compensated in each receiver's density matrix to preserve the product.
const AP1_TO_RECORDS: DMat3 = DMat3::from_cols(
    DVec3::new(
        0.9809888565623981,
        -0.08900073679004482,
        -0.01640305873995957,
    ),
    DVec3::new(0.0165653382963941, 1.0768367615599814, -0.05760279497813759),
    DVec3::new(
        0.002443704708252037,
        0.012162590161797432,
        1.074017079695415,
    ),
);

pub(super) fn paper(ap1: DVec3) -> DVec3 {
    protect(AP1_TO_RECORDS * ap1)
}

pub(super) fn scanner(ap1: DVec3) -> DVec3 {
    // Paper retains the fitted white. The scanner solves its own neutral
    // anchors and therefore uses unit-white records on each receiver.
    protect((AP1_TO_RECORDS * ap1) / (AP1_TO_RECORDS * DVec3::ONE))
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
