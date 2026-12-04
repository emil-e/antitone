//! Compare the central attenuation with distinct nearby marks, at two template sizes.
const HALF: i32 = 116;
pub(super) const SIDE: usize = 233;
const STRIDE: usize = SIDE + 1;
const RANGE: i32 = 96;

pub(super) struct Surround {
    integral: Vec<f64>,
    responses: Vec<f32>,
}
impl Surround {
    pub(super) fn new() -> Self {
        Self {
            integral: vec![0.; STRIDE * STRIDE],
            responses: vec![0.; SIDE * SIDE],
        }
    }
    fn index(x: i32, y: i32) -> usize {
        (y + HALF) as usize * SIDE + (x + HALF) as usize
    }
    pub(super) fn describe(
        &mut self,
        point: [usize; 2],
        size: [usize; 2],
        mut log_green: impl FnMut(i32, i32) -> f32,
        out: &mut Vec<f32>,
    ) {
        // Summed areas make template means constant-cost without discarding input pixels.
        for y in 0..SIDE {
            let mut row = 0.;
            for x in 0..SIDE {
                row += f64::from(log_green(x as i32 - HALF, y as i32 - HALF));
                let i = (y + 1) * STRIDE + x + 1;
                self.integral[i] = row + self.integral[i - STRIDE];
            }
        }
        for radius in [1, 3] {
            out.extend(self.repetition(radius, point, size));
        }
    }
    fn mean(&self, x: i32, y: i32, r: i32) -> f32 {
        let i = (HALF + y - r) as usize * STRIDE + (HALF + x - r) as usize;
        let n = (2 * r + 1) as usize;
        let s = &self.integral;
        ((s[i + STRIDE * n + n] - s[i + n] - s[i + STRIDE * n] + s[i]) / (n * n) as f64) as f32
    }
    fn template(&self, x: i32, y: i32, r: i32) -> [f32; 25] {
        let step = 2 * r + 1;
        let mut cells = std::array::from_fn(|i| {
            self.mean(
                x + step * ((i % 5) as i32 - 2),
                y + step * ((i / 5) as i32 - 2),
                r,
            )
        });
        let mean = cells.iter().sum::<f32>() / 25.;
        let mut energy = 0.;
        for c in &mut cells {
            *c -= mean;
            energy += *c * *c;
        }
        let norm = energy.sqrt().max(1e-6);
        for c in &mut cells {
            *c /= norm;
        }
        cells
    }
    fn repetition(&mut self, r: i32, point: [usize; 2], size: [usize; 2]) -> [f32; 4] {
        let outer = 5 * r + 2;
        let amplitude = |s: &Self, x, y| s.mean(x, y, outer) - s.mean(x, y, r);
        let mut center = (0, 0, amplitude(self, 0, 0));
        for y in -3..=3 {
            for x in -3..=3 {
                let d = amplitude(self, x, y);
                if d > center.2 {
                    center = (x, y, d);
                }
            }
        }
        let depth = center.2.max(0.01);
        let target = self.template(center.0, center.1, r);
        for y in -RANGE - 1..=RANGE + 1 {
            for x in -RANGE - 1..=RANGE + 1 {
                self.responses[Self::index(x, y)] = amplitude(self, x, y);
            }
        }
        let mut maxima = Vec::new();
        let mut area = 0;
        for y in -RANGE..=RANGE {
            for x in -RANGE..=RANGE {
                if !(52 * 52..=RANGE * RANGE).contains(&(x * x + y * y)) {
                    continue;
                }
                // Near a raster edge count only observed templates, never padded repetitions.
                let xx = point[0] as i64 + i64::from(x);
                let yy = point[1] as i64 + i64::from(y);
                let margin = i64::from(outer + 1);
                if xx < margin
                    || yy < margin
                    || xx + margin >= size[0] as i64
                    || yy + margin >= size[1] as i64
                {
                    continue;
                }
                area += 1;
                let d = self.responses[Self::index(x, y)];
                if d < 0.25 * depth
                    || (-1..=1)
                        .any(|j| (-1..=1).any(|i| self.responses[Self::index(x + i, y + j)] > d))
                {
                    continue;
                }
                let other = self.template(x, y, r);
                let similarity = other
                    .iter()
                    .zip(target)
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
                    .clamp(0., 1.);
                maxima.push((similarity * (d / depth).min(depth / d), x, y));
            }
        }
        maxima.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
        let mut distinct: Vec<(f32, i32, i32)> = Vec::new();
        for m in maxima {
            if m.0 < 0.5 && distinct.len() >= 3 {
                break;
            }
            if distinct
                .iter()
                .all(|q| (q.1 - m.1).pow(2) + (q.2 - m.2).pow(2) > (2 * r + 2).pow(2))
            {
                distinct.push(m);
            }
        }
        let strength = |i| distinct.get(i).map_or(0., |m: &(f32, i32, i32)| m.0);
        let density = |threshold| {
            let scale = 20000. / area.max(1) as f32;
            (1. + scale * distinct.iter().filter(|m| m.0 >= threshold).count() as f32).ln()
        };
        [strength(0), strength(2), density(0.5), density(0.75)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_neighbour_is_a_stronger_match_than_an_isolated_spot() {
        let mut patch = Surround::new();
        let mut scores = Vec::new();
        for repeat in [false, true] {
            let mut f = Vec::new();
            patch.describe(
                [120, 120],
                [241, 241],
                |x, y| {
                    let spot = |u: i32, v: i32| (-((u * u + v * v) as f32) / 23.).exp();
                    -spot(x, y) - if repeat { spot(x - 69, y - 7) } else { 0. }
                },
                &mut f,
            );
            scores.push(f);
        }
        for i in [0, 4] {
            assert!(scores[0][i] < 0.001 && scores[1][i] > 0.999);
        }
    }
}
