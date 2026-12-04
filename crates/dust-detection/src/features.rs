//! Local contrast and the connected shape of an attenuation in log transmission.
const RADIUS: i32 = 32;
const SIDE: usize = 65;
type Rgb = [f32; 3];

pub(super) fn describe(mut pixel: impl FnMut(i32, i32) -> Rgb) -> Vec<f32> {
    let mut pixels = Vec::with_capacity(SIDE * SIDE);
    for y in -RADIUS..=RADIUS {
        for x in -RADIUS..=RADIUS {
            pixels.push(pixel(x, y).map(|p| p.max(1e-6).ln()));
        }
    }
    let patch = Detail(pixels);
    let mut features = Vec::with_capacity(42);
    for radius in [3, 7, 15] {
        features.extend(patch.contrast(radius));
    }
    patch.shape(&mut features);
    features
}

fn index(x: i32, y: i32) -> usize {
    (y + RADIUS) as usize * SIDE + (x + RADIUS) as usize
}
fn quantile(sorted: &[f32], fraction: f32) -> f32 {
    sorted[((sorted.len() - 1) as f32 * fraction).round() as usize]
}
struct Detail(Vec<Rgb>);
impl Detail {
    fn at(&self, x: i32, y: i32) -> Rgb {
        self.0[index(x, y)]
    }

    fn contrast(&self, radius: i32) -> [f32; 8] {
        let mut core = Vec::new();
        let mut ring = Vec::new();
        let mut sectors = [(0., 0usize); 8];
        let mut sums = [[0f32; 3]; 2];
        let mut roughness = 0.;
        for y in -2 * radius..=2 * radius {
            for x in -2 * radius..=2 * radius {
                let distance = x * x + y * y;
                let rgb = self.at(x, y);
                let sum = if distance <= radius * radius / 4 {
                    core.push(rgb[1]);
                    &mut sums[0]
                } else if (radius * radius..=4 * radius * radius).contains(&distance) {
                    ring.push(rgb[1]);
                    let octant = 4 * usize::from(x < 0)
                        + 2 * usize::from(y < 0)
                        + usize::from(x.abs() > y.abs());
                    sectors[octant].0 += rgb[1];
                    sectors[octant].1 += 1;
                    roughness += (rgb[1] - self.at(x + 1, y)[1]).abs()
                        + (rgb[1] - self.at(x, y + 1)[1]).abs();
                    &mut sums[1]
                } else {
                    continue;
                };
                for (s, v) in sum.iter_mut().zip(rgb) {
                    *s += v;
                }
            }
        }
        core.sort_unstable_by(f32::total_cmp);
        ring.sort_unstable_by(f32::total_cmp);
        let dark = quantile(&core, 0.25);
        let contrast = quantile(&ring, 0.5) - dark;
        let variation = quantile(&ring, 0.75) - quantile(&ring, 0.25);
        let mut surround = sectors.map(|(sum, count)| sum / count as f32);
        surround.sort_by(f32::total_cmp);
        let mut channels: [f32; 3] = std::array::from_fn(|c| {
            sums[1][c] / ring.len() as f32 - sums[0][c] / core.len() as f32
        });
        channels.sort_by(f32::total_cmp);
        [
            contrast,
            contrast / (0.015 + variation),
            surround[1] - dark,
            surround[7] - surround[0],
            variation,
            roughness / (2 * ring.len()) as f32,
            channels[0],
            channels[2] - channels[0],
        ]
    }

    fn shape(&self, features: &mut Vec<f32>) {
        let mut rim = Vec::new();
        for y in -RADIUS..=RADIUS {
            for x in -RADIUS..=RADIUS {
                if (22 * 22..=30 * 30).contains(&(x * x + y * y)) {
                    rim.push(self.at(x, y)[1]);
                }
            }
        }
        rim.sort_by(f32::total_cmp);
        let background = quantile(&rim, 0.5);
        let mut seed = (0, 0);
        for y in -3..=3 {
            for x in -3..=3 {
                if self.at(x, y)[1] < self.at(seed.0, seed.1)[1] {
                    seed = (x, y);
                }
            }
        }
        let depth = background - self.at(seed.0, seed.1)[1];
        for fraction in [0.35, 0.65] {
            features.extend(self.component(seed, background - (fraction * depth).max(0.012)));
        }
    }

    fn component(&self, seed: (i32, i32), limit: f32) -> [f32; 5] {
        let mut stack = vec![seed];
        let mut seen = [false; SIDE * SIDE];
        let (mut count, mut farthest, mut boundary) = (0, 0, 0);
        let (mut sx, mut sy, mut xx, mut xy, mut yy) = (0., 0., 0., 0., 0.);
        while let Some((x, y)) = stack.pop() {
            if x.abs() > RADIUS || y.abs() > RADIUS {
                continue;
            }
            let i = index(x, y);
            if std::mem::replace(&mut seen[i], true) || self.0[i][1] > limit {
                continue;
            }
            count += 1;
            let (u, v) = (x as f32, y as f32);
            sx += u;
            sy += v;
            xx += u * u;
            xy += u * v;
            yy += v * v;
            farthest = farthest.max(x * x + y * y);
            boundary += i32::from(x.abs() == RADIUS || y.abs() == RADIUS);
            stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
        }
        let n = count.max(1) as f32;
        let vx = xx / n - (sx / n).powi(2);
        let vy = yy / n - (sy / n).powi(2);
        let covariance = xy / n - sx * sy / (n * n);
        let elongation =
            ((vx - vy).powi(2) + 4. * covariance * covariance).sqrt() / (vx + vy + 0.1);
        [
            n.ln(),
            (farthest as f32).sqrt(),
            elongation,
            boundary as f32,
            sx.hypot(sy) / n,
        ]
    }
}
