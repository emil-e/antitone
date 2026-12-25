//! Smooth ACEScct coordinates for generated cubes. Allocate samples around
//! middle grey and low chroma without a seam between hues or a reduced domain.
use super::{authoring, failure};
use crate::{Error, photographic::stages::look};
use glam::{DMat3, DVec3};
use std::sync::LazyLock;

pub(super) const CONTRACT: &str = "acescct-ap1-d60-smooth-rgb-tetrahedral-v1";

struct Tone {
    grey: f64,
    weight: f64,
    low: f64,
    span: f64,
}

fn toe(q: f64) -> f64 {
    (0.01 + q * q).sqrt()
}

fn base(q: f64, grey: f64) -> f64 {
    let d = q - grey;
    q + 0.5 * d / (0.04 + d * d).sqrt()
}

static TONE: LazyLock<Tone> = LazyLock::new(|| {
    let grey = look::encode(0.18);
    let lo = authoring::DOMAIN_MIN;
    let hi = authoring::domain_max();
    // Solve for the toe weight that places grey midway between the two faces.
    let weight =
        (2. * grey - base(lo, grey) - base(hi, grey)) / (toe(lo) + toe(hi) - 2. * toe(grey));
    let low = base(lo, grey) + weight * toe(lo);
    let high = base(hi, grey) + weight * toe(hi);
    Tone {
        grey,
        weight,
        low,
        span: high - low,
    }
});

#[cfg(feature = "gpu")]
pub(super) fn tone_parameters() -> [f32; 4] {
    [TONE.grey, TONE.weight, TONE.low, TONE.span].map(|v| v as f32)
}

impl Tone {
    fn axis(&self, q: f64) -> f64 {
        (base(q, self.grey) + self.weight * toe(q) - self.low) / self.span
    }

    fn inverse(&self, y: f64) -> Result<f64, Error> {
        let lo = authoring::DOMAIN_MIN;
        let hi = authoring::domain_max();
        let mut q = lo + y * (hi - lo);
        for _ in 0..14 {
            let error = (self.axis(q) - y) * self.span;
            if error.abs() <= 2e-14 {
                return Ok(q);
            }
            let d = q - self.grey;
            let r = 0.04 + d * d;
            let derivative = 1. + self.weight * q / toe(q) + 0.02 / (r * r.sqrt());
            q = (q - error / derivative).clamp(lo, hi);
        }
        Err(failure("could not invert reproduction tone coordinate"))
    }
}

fn chroma(x: DVec3) -> (DVec3, f64) {
    let c = x - x.element_sum() / 3.;
    let radius = (0.0036 + c.length_squared()).sqrt();
    (c / radius, radius)
}

fn gain(x: DVec3) -> DVec3 {
    // Each face stays on that face, even when the other two channels move.
    0.4 * x * (1. - x)
}

pub(super) fn position(encoded: DVec3) -> DVec3 {
    let x = encoded.map(|q| TONE.axis(q.clamp(authoring::DOMAIN_MIN, authoring::domain_max())));
    let (direction, _) = chroma(x);
    x + gain(x) * direction
}

fn inverse_chroma(target: DVec3) -> Result<DVec3, Error> {
    let mut x = target;
    for _ in 0..14 {
        let (direction, radius) = chroma(x);
        let scale = gain(x);
        let error = x + scale * direction - target;
        if error.abs().max_element() <= 2e-14 {
            return Ok(x);
        }

        // Newton step for the coupled RGB map. Differentiating the softened
        // direction removes the mean, then its radial component.
        let column = |axis: DVec3| {
            let tangent = axis - 1. / 3. - direction * direction.dot(axis);
            axis * (1. + 0.4 * (1. - 2. * x) * direction) + scale * tangent / radius
        };
        let jacobian = DMat3::from_cols(column(DVec3::X), column(DVec3::Y), column(DVec3::Z));
        x = (x - jacobian.inverse() * error).clamp(DVec3::ZERO, DVec3::ONE);
    }
    Err(failure("could not invert reproduction chroma coordinates"))
}

pub(super) fn scene(position: DVec3) -> Result<DVec3, Error> {
    let x = inverse_chroma(position)?;
    let encoded = DVec3::new(TONE.inverse(x.x)?, TONE.inverse(x.y)?, TONE.inverse(x.z)?);
    Ok(encoded.map(look::decode))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_nodes_invert_inside_the_window_and_preserve_the_faces_and_centre() {
        let last = authoring::DEFAULT_GRID - 1;
        let lo = look::decode(authoring::DOMAIN_MIN);
        let hi = look::decode(authoring::domain_max());
        let grey = scene(DVec3::splat(0.5)).unwrap();
        assert!((grey - 0.18).abs().max_element() < 1e-14);

        let mut maximum = 0_f64;
        for b in 0..=last {
            for g in 0..=last {
                for r in 0..=last {
                    let p = DVec3::from_array([r, g, b].map(f64::from)) / f64::from(last);
                    let rgb = scene(p).unwrap();
                    for c in 0..3 {
                        assert!((lo..=hi).contains(&rgb[c]));
                        if p[c] == 0. {
                            assert_eq!(rgb[c], lo);
                        } else if p[c] == 1. {
                            assert_eq!(rgb[c], hi);
                        }
                    }
                    let actual = position(rgb.map(look::encode));
                    maximum = maximum.max((actual - p).abs().max_element());
                }
            }
        }
        // Includes both inverse solves and the ACEScct decode/encode round trip.
        assert!(maximum < 1e-13, "{maximum}");
    }
}
