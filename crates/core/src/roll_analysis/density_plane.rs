//! A shared plane of within-picture variation in scanner-corrected densities.
use super::FittedInversion;
use crate::{
    color::{Balance, ap1_to_cones, opponent_coordinates},
    processing::film_basis::{K_DENSITY, K_TO_AP1},
};
use glam::{DMat2, DMat3, DVec3};

pub(super) struct RollCovariance {
    sum: DMat3,
    pictures: usize,
}

impl RollCovariance {
    pub(super) fn new() -> Self {
        Self {
            sum: DMat3::ZERO,
            pictures: 0,
        }
    }

    pub(super) fn add(&mut self, picture: &[DVec3]) {
        if picture.is_empty() {
            return;
        }
        // Exclude between-picture shifts in exposure and colour. Each picture
        // contributes its population covariance regardless of its sample count.
        let count = picture.len() as f64;
        let mean = picture.iter().sum::<DVec3>() / count;
        let mut scatter = DMat3::ZERO;
        for &density in picture {
            let d = density - mean;
            scatter += DMat3::from_cols(d * d.x, d * d.y, d * d.z);
        }
        self.sum += scatter / count;
        self.pictures += 1;
    }

    pub(super) fn constrain(self, mut fit: FittedInversion) -> FittedInversion {
        if self.pictures != 0
            && let Some(normal) = plane_normal(self.sum / self.pictures as f64)
            && let Some((gamma, axes)) = project(normal, fit.negative.gamma_balance())
        {
            fit.negative.set_gamma_balance(gamma);
            fit.wb_axes = axes;
        }
        fit
    }
}

// Jacobi rotations diagonalize a symmetric 3×3 covariance while accumulating
// its principal directions. Only the least-variance direction must be unique.
fn plane_normal(mut covariance: DMat3) -> Option<DVec3> {
    let trace = covariance.diagonal().element_sum();
    let mut basis = DMat3::IDENTITY;
    for _ in 0..8 {
        let mut converged = true;
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            let cross = covariance.col(i)[j];
            if cross.abs() <= trace * f64::EPSILON {
                continue;
            }
            converged = false;
            let difference = covariance.col(i)[i] - covariance.col(j)[j];
            let angle = 0.5 * (2. * cross).atan2(difference);
            let (s, c) = angle.sin_cos();
            let mut rotation = DMat3::IDENTITY;
            rotation.col_mut(i)[i] = c;
            rotation.col_mut(i)[j] = s;
            rotation.col_mut(j)[i] = -s;
            rotation.col_mut(j)[j] = c;
            covariance = rotation.transpose() * covariance * rotation;
            basis *= rotation;
        }
        if converged {
            let variance = covariance.diagonal();
            let mut order = [0, 1, 2];
            order.sort_unstable_by(|&a, &b| variance[a].total_cmp(&variance[b]));
            // Flat, effectively linear or isotropic f32 measurements don't
            // resolve a normal. A density spread below 1e-6 is indistinct.
            let gap = variance[order[1]] - variance[order[0]];
            return (gap > (trace * f64::from(f32::EPSILON)).max(1e-12))
                .then(|| basis.col(order[0]));
        }
    }
    None
}

fn project(normal: DVec3, endpoint: Balance) -> Option<(Balance, DMat2)> {
    // Near a neutral ramp the shared characteristic contributes a common
    // derivative. Map balanced densities to relative cone changes there.
    let response = ap1_to_cones() * K_TO_AP1 * K_DENSITY;
    let to_cones = DMat3::from_diagonal((response * DVec3::ONE).recip()) * response;
    let slopes = endpoint.offsets().ok()?.exp();
    let to_density = DMat3::from_diagonal(slopes) * to_cones.inverse();

    // Transform the plane equation, not a vector lying in the plane.
    // Move the endpoint (unit neutral here) along the chromatic normal,
    // preserving mean and the unconstrained component.
    let n = to_density.transpose() * normal;
    let chroma = (n - DVec3::splat(n.element_sum() / 3.)).try_normalize()?;
    let neutral = DVec3::ONE - chroma * (n.element_sum() / n.dot(chroma));
    let ray = to_density * neutral;
    if ray.min_element() <= 0. {
        return None;
    }
    let offsets = opponent_coordinates(ray.ln());
    let gamma = Balance {
        warmth: offsets.x,
        tint: offsets.y,
    }
    .validate()
    .ok()?;
    let across = opponent_coordinates(n).try_normalize()?;
    let axes = DMat2::from_cols(-across.perp(), across);
    Some((gamma, axes))
}
