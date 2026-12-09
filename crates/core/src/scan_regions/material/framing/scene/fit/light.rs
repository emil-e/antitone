use super::*;

/// Exact row coverage of known exterior-connected shine-through. Interior reflections/unknown
/// bright samples are not silently promoted to an exterior film cut.
pub(super) struct ExteriorLight {
    size: [u32; 2],
    prefix: Vec<u32>,
    present: bool,
}

impl ExteriorLight {
    pub(super) fn new(capture: &Capture, roles: &[Role]) -> Self {
        let [width, height] = capture.size.map(|value| value as usize);
        let allowed: Vec<_> = roles
            .iter()
            .map(|&role| role == Role::BrighterThanBase)
            .collect();
        let connected = super::super::super::super::connected(&allowed, width, height);
        let mut mask = vec![false; width * height];
        for &index in &connected {
            mask[index] = true;
        }
        let mut prefix = vec![0u32; (width + 1) * height];
        for y in 0..height {
            for x in 0..width {
                prefix[y * (width + 1) + x + 1] =
                    prefix[y * (width + 1) + x] + u32::from(mask[y * width + x]);
            }
        }
        Self {
            size: capture.size,
            prefix,
            present: !connected.is_empty(),
        }
    }

    pub(super) fn intersects(&self, frame: &PictureGeometry) -> bool {
        if !self.present {
            return false;
        }
        let (s, c) = frame.angle.to_radians().sin_cos();
        let width = self.size[0] as usize;
        for row in 0..self.size[1] as usize {
            let y = row as f64 + 0.5;
            let mut low = 0f64;
            let mut high = f64::from(self.size[0]);
            let mut empty = false;
            for (side, bound) in frame.sides.iter().enumerate() {
                let Some(bound) = bound else {
                    continue;
                };
                let (a, b) = if side < 2 { (c, s) } else { (-s, c) };
                let increasing = side == 0 || side == 2;
                if a.abs() < 1e-12 {
                    if (increasing && b * y < *bound) || (!increasing && b * y >= *bound) {
                        empty = true;
                        break;
                    }
                } else {
                    let x = (bound - b * y) / a;
                    if increasing == (a > 0.) {
                        low = low.max(x);
                    } else {
                        high = high.min(x);
                    }
                }
            }
            if empty || high <= low {
                continue;
            }
            let start = (low - 0.5).ceil().clamp(0., width as f64) as usize;
            let end = (high - 0.5).ceil().clamp(0., width as f64) as usize;
            if end > start
                && self.prefix[row * (width + 1) + end] > self.prefix[row * (width + 1) + start]
            {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    #[test]
    fn exterior_light_row_queries_match_all_pixel_centres_for_tilted_frames() {
        let (capture, _, scene) = fixture([64, 48], [8., 59., 6., 42.], Some(59.), false);
        let roles = scene.roles(&capture);
        let light = ExteriorLight::new(&capture, &roles);
        for angle in [-3., 0., 3.] {
            for right in [55.2, 58.8, 61.2] {
                let physical = PictureGeometry {
                    size: capture.size,
                    angle,
                    sides: [Some(8.2), Some(right), Some(6.2), Some(42.2)],
                };
                let brute = (0..48).any(|y| {
                    (0..64).any(|x| {
                        roles[y * 64 + x] == Role::BrighterThanBase
                            && in_hypothesis([x as f64 + 0.5, y as f64 + 0.5], &physical, None)
                    })
                });
                assert_eq!(light.intersects(&physical), brute);
            }
        }
    }

    #[test]
    fn a_one_pixel_film_cut_is_not_hidden_by_sparse_crop_or_perimeter_probes() {
        let (capture, _, scene) = fixture([64, 48], [8., 59., 6., 42.], Some(59.), false);
        let roles = scene.roles(&capture);
        let physical = PictureGeometry {
            size: capture.size,
            angle: 0.,
            sides: [Some(8.), Some(60.), Some(6.), Some(42.)],
        };
        assert!(ExteriorLight::new(&capture, &roles).intersects(&physical));
    }
}
