//! Prepare the cast-centred RGB view and its aligned original-chroma evidence.

use crate::color::{BRADFORD, ap1_to_cones, opponent, opponent_coordinates};
use antitone_dinov2::PHOTO_SIDE;
use glam::{DMat3, DVec2, DVec3, Mat3, Vec3};

pub(super) const SITES: usize = 32;
pub(super) const PATCHES: usize = SITES / 2;
const GREY: usize = 512;
const MIN_CONE: f64 = 1e-10;
const MIN_SPREAD_PATCHES: usize = 32;

pub(super) struct Photo {
    pub(super) pixels: Vec<f32>,
    pub(super) grid: Vec<f32>,
    pub(super) mask: Vec<f32>,
    pub(super) measured: Vec<Option<DVec2>>,
    pub(super) chroma_spread: Option<f64>,
}

impl Photo {
    pub(super) fn new(
        [width, height]: [usize; 2],
        positive: &[Vec3],
        support: &[bool],
    ) -> Option<Self> {
        let mut low = [width, height];
        let mut high = [0, 0];
        for (i, _) in support.iter().enumerate().filter(|(_, inside)| **inside) {
            let at = [i % width, i / width];
            for k in 0..2 {
                low[k] = low[k].min(at[k]);
                high[k] = high[k].max(at[k] + 1);
            }
        }
        if low[0] >= high[0] {
            return None;
        }

        // The encoder sees the supported picture box, stretched to a square. Grid sites
        // still point to the source samples whose chroma supplies the WB measurements.
        let [w, h] = [high[0] - low[0], high[1] - low[1]];
        let at = |x: usize, y: usize| (low[1] + y) * width + low[0] + x;
        let cones = ap1_to_cones();
        let white = cones * DVec3::ONE;
        let (cones_f32, white_f32) = (cones.as_mat3(), white.as_vec3());
        let native_cone = |i: usize| (cones * positive[i].as_dvec3()) / white;
        let usable = |z: DVec3| z.is_finite() && z.min_element() > MIN_CONE;
        let mut grid = Vec::with_capacity(SITES * SITES * 2);
        let mut mask = Vec::with_capacity(SITES * SITES);
        let mut sums = vec![DVec2::ZERO; PATCHES * PATCHES];
        let mut centre_sums = sums.clone();
        let mut counts = vec![0; PATCHES * PATCHES];
        for j in 0..SITES {
            let y = (2 * j + 1) * h / (2 * SITES);
            for i in 0..SITES {
                let x = (2 * i + 1) * w / (2 * SITES);
                grid.extend([
                    ((2 * x + 1) as f64 / w as f64 - 1.) as f32,
                    ((2 * y + 1) as f64 / h as f64 - 1.) as f32,
                ]);
                let pixel = at(x, y);
                let z = (cones_f32 * positive[pixel]) / white_f32;
                let good = support[pixel] && z.is_finite() && z.min_element() > MIN_CONE as f32;
                mask.push(if good { 1. } else { 0. });
                if good {
                    let patch = j / 2 * PATCHES + i / 2;
                    let measured = opponent_coordinates(z.ln().as_dvec3());
                    sums[patch] += measured;
                    // Centre on the voting support, in the precision used for the dense image.
                    let native = native_cone(pixel);
                    centre_sums[patch] += if usable(native) {
                        opponent_coordinates(native.ln())
                    } else {
                        // At the eligibility threshold, keep the same site as the measurement.
                        measured
                    };
                    counts[patch] += 1;
                }
            }
        }
        let (centre, count) = centre_sums
            .into_iter()
            .zip(&counts)
            .filter(|&(_, &n)| n > 0)
            .fold((DVec2::ZERO, 0), |(sum, count), (z, &n)| {
                (sum + z / f64::from(n), count + 1)
            });
        if count == 0 {
            return None;
        }
        let centre = centre / f64::from(count);
        let measured: Vec<_> = sums
            .into_iter()
            .zip(counts)
            .map(|(z, n)| (n > 0).then(|| z / f64::from(n)))
            .collect();
        // A tiny picture can repeat source sites in the voting grid; they are not
        // independent evidence of low chroma variation.
        let chroma_spread = if w >= SITES && h >= SITES {
            chroma_spread(&measured)
        } else {
            None
        };

        let mut light = Vec::with_capacity(w * h);
        let mut levels = Vec::new();
        let mut chroma = [Vec::with_capacity(w * h), Vec::with_capacity(w * h)];
        for y in 0..h {
            for x in 0..w {
                let i = at(x, y);
                let z = native_cone(i);
                let (brightness, relative) = if usable(z) {
                    let logs = z.ln();
                    let brightness = (logs.element_sum() / 3.).exp();
                    let relative = if support[i] {
                        levels.push(brightness);
                        opponent_coordinates(logs) - centre
                    } else {
                        DVec2::ZERO
                    };
                    (brightness, relative)
                } else {
                    (0., DVec2::ZERO)
                };
                light.push(brightness);
                chroma[0].push(relative.x as f32);
                chroma[1].push(relative.y as f32);
            }
        }
        let pixels = encoder_pixels([w, h], light, levels, chroma);
        Some(Self {
            pixels,
            grid,
            mask,
            measured,
            chroma_spread,
        })
    }
}

fn chroma_spread(patches: &[Option<DVec2>]) -> Option<f64> {
    let (sum, count) = patches
        .iter()
        .flatten()
        .fold((DVec2::ZERO, 0), |(sum, n), &chroma| (sum + chroma, n + 1));
    if count < MIN_SPREAD_PATCHES {
        return None;
    }
    let mean = sum / count as f64;
    let squared_deviations: f64 = patches
        .iter()
        .flatten()
        .map(|chroma| (*chroma - mean).length_squared())
        .sum();
    Some((squared_deviations / count as f64).sqrt())
}

fn encoder_pixels(
    size: [usize; 2],
    light: Vec<f64>,
    mut supported_levels: Vec<f64>,
    chroma: [Vec<f32>; 2],
) -> Vec<f32> {
    supported_levels.sort_unstable_by(f64::total_cmp);
    let gain = if supported_levels.is_empty() {
        1.
    } else {
        (0.18 / median(&supported_levels)).clamp(0.0625, 16.)
    };
    let grey = light
        .into_iter()
        .map(|z| encode_grey(z * gain))
        .collect::<Vec<_>>();
    let grey = resize(&grey, size, GREY, true);
    let [warmth, tint] = chroma.map(|channel| resize(&channel, size, GREY, false));
    let rgb_from_cone = srgb_from_normalised_cones();
    let mut channels = std::array::from_fn::<_, 3, _>(|_| Vec::with_capacity(GREY * GREY));
    for ((grey, warmth), tint) in grey.into_iter().zip(warmth).zip(tint) {
        let grey = grey / 255.;
        let luminance = if grey <= 0.04045 {
            grey / 12.92
        } else {
            ((grey + 0.055) / 1.055).powf(2.4)
        };
        let log_chroma = opponent(warmth.into(), tint.into()).as_vec3();
        let ray = rgb_from_cone * log_chroma.exp();
        let linear = with_luminance(ray, luminance);
        for (c, x) in channels.iter_mut().zip(linear.to_array()) {
            let encoded = if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * x.powf(1. / 2.4) - 0.055
            };
            c.push((255. * encoded).round_ties_even() / 255.);
        }
    }
    let means = [0.485, 0.456, 0.406];
    let deviations = [0.229, 0.224, 0.225];
    channels
        .into_iter()
        .enumerate()
        .flat_map(|(c, channel)| {
            resize(&channel, [GREY, GREY], PHOTO_SIDE, false)
                .into_iter()
                .map(move |x| (x - means[c]) / deviations[c])
        })
        .collect()
}

// Fixed display basis used for DINO input, independent of the project's output transform.
const SRGB_TO_XYZ: DMat3 = DMat3::from_cols(
    DVec3::new(0.4124564, 0.2126729, 0.0193339),
    DVec3::new(0.3575761, 0.7151522, 0.1191920),
    DVec3::new(0.1804375, 0.0721750, 0.9503041),
);

fn srgb_from_normalised_cones() -> Mat3 {
    let to_cones = BRADFORD * SRGB_TO_XYZ;
    (to_cones.inverse() * DMat3::from_diagonal(to_cones * DVec3::ONE)).as_mat3()
}

fn with_luminance(ray: Vec3, luminance: f32) -> Vec3 {
    let y = SRGB_TO_XYZ.row(1).as_vec3();
    let delta = luminance * (ray / y.dot(ray) - Vec3::ONE);
    // Reduce saturation toward the grey of the same luminance instead of clipping channels.
    let fraction = delta.to_array().into_iter().fold(1_f32, |t, d| {
        if d < 0. {
            t.min(-luminance / d)
        } else if d > 0. {
            t.min((1. - luminance) / d)
        } else {
            t
        }
    });
    (Vec3::splat(luminance) + fraction * delta).clamp(Vec3::ZERO, Vec3::ONE)
}

fn encode_grey(light: f64) -> f32 {
    let x = (light / (1. + 0.18 * light)).clamp(0., 1.);
    let encoded = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    };
    (255. * encoded).round_ties_even() as f32
}

fn tent(input: usize, output: usize) -> Vec<(usize, Vec<f64>)> {
    let scale = input as f64 / output as f64;
    let support = scale.max(1.);
    (0..output)
        .map(|i| {
            let centre = (i as f64 + 0.5) * scale;
            let lo = (centre - support + 0.5).max(0.) as usize;
            let hi = ((centre + support + 0.5) as usize).min(input);
            let mut kernel: Vec<_> = (lo..hi)
                .map(|j| (1. - ((j as f64 + 0.5 - centre) / support).abs()).max(0.))
                .collect();
            let total = kernel.iter().sum::<f64>();
            kernel.iter_mut().for_each(|v| *v /= total);
            (lo, kernel)
        })
        .collect()
}

fn resize(input: &[f32], [width, height]: [usize; 2], side: usize, bytes: bool) -> Vec<f32> {
    let xs = tent(width, side);
    let ys = tent(height, side);
    let filter = |start: usize, weights: &[f64], at: &dyn Fn(usize) -> f32| {
        let sum: f64 = weights
            .iter()
            .enumerate()
            .map(|(i, v)| {
                // Pillow uses fixed-point coefficients before each byte-rounded pass.
                let coefficient = if bytes {
                    (v * 4194304.).round() / 4194304.
                } else {
                    *v
                };
                coefficient * f64::from(at(start + i))
            })
            .sum();
        if bytes {
            sum.round() as f32
        } else {
            sum as f32
        }
    };
    let mut rows = Vec::with_capacity(side * height);
    for row in input.chunks_exact(width) {
        for (start, kernel) in &xs {
            rows.push(filter(*start, kernel, &|i| row[i]));
        }
    }
    let mut output = Vec::with_capacity(side * side);
    for (start, kernel) in &ys {
        for x in 0..side {
            output.push(filter(*start, kernel, &|i| rows[i * side + x]));
        }
    }
    output
}

fn median(sorted: &[f64]) -> f64 {
    f64::midpoint(sorted[(sorted.len() - 1) / 2], sorted[sorted.len() / 2])
}
