//! Statistical picture support, independent of any proposed film colour or frame.
//! The window can supply picture samples, not physical edges or a material mask.
use super::{Base, Capture};
use crate::scan_regions::{Quad, sampler::quantile};
use std::ops::Range;

pub(super) struct Interior {
    pub picture: Quad,
    // Upper patch ranks per channel, in log2 camera units.
    high: [[f64; 4]; 3],
}

impl Interior {
    /// Clear film should transmit at least as much as the picture in every channel.
    /// Allow 25% headroom, then charge up to one edge per rank over half a stop.
    /// A sustained contradiction can outweigh several sides; one defect cannot.
    pub fn penalty(&self, base: &Base) -> f64 {
        (0..4)
            .map(|rank| {
                let excess = (0..3)
                    .map(|channel| self.high[channel][rank] - base.mean[channel])
                    .fold(0., f64::max);
                ((excess - 1.25_f64.log2()) / 0.5).clamp(0., 1.)
            })
            .sum()
    }
}

const DETAIL: usize = 32;

pub(super) fn observe(capture: &Capture) -> Option<Interior> {
    // Tile the capture with disjoint 3x3 patches, trimming equally at both
    // ends so reversing an axis preserves the sample lattice.
    let [stride, rows] = capture.size.map(|n| n as usize);
    let [ox, oy] = [stride, rows].map(|n| (3 - n % 3) % 3);
    let width = (stride - 2 * ox) / 3;
    let height = (rows - 2 * oy) / 3;
    if width < DETAIL || height < DETAIL {
        return None;
    }

    let patch = |x, y| (oy + 3 * y) * stride + ox + 3 * x;
    let mut image = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let centre = capture.rgb[patch(x, y) + stride + 1];
            let product = centre
                .into_iter()
                .map(|v| f64::from(v.max(f32::MIN_POSITIVE)))
                .product::<f64>();
            image.push((product.log2() / 3.) as f32);
        }
    }

    let mut values = image.clone();
    let bright = quantile(&mut values, 0.9);
    let xs = span(width, height, bright, |x, y| image[y * width + x])?;
    let ys = span(height, width, bright, |y, x| image[y * width + x])?;
    values.clear();
    for y in ys.clone() {
        values.extend_from_slice(&image[y * width + xs.start..y * width + xs.end]);
    }

    // Reject low contrast, very dark intrusions and a detached bright tail
    // (e.g. bare light). Thresholds here and below are empirical, in stops.
    let high = quantile(&mut values, 0.9);
    if high - quantile(&mut values, 0.1) < 0.4
        || quantile(&mut values, 0.001) < high - 6.
        || quantile(&mut values, 0.999) - quantile(&mut values, 0.99) > 1.
    {
        return None;
    }

    let (w, h) = (xs.len(), ys.len());
    let at = |x: usize, y: usize| image[(ys.start + y) * width + xs.start + x];
    // A broad bright surround on all four sides can delimit a smooth
    // picture even where gradual transitions supply no physical lines.
    // In that case a separator must reach the surround, not just the
    // brightest part of the picture.
    let plateau = |i: usize| (image[i] - bright).abs() <= 0.06;
    let enclosed = (0..width).all(|x| plateau(x) && plateau((height - 1) * width + x))
        && (0..height).all(|y| plateau(y * width) && plateau((y + 1) * width - 1));
    let clear = if enclosed {
        bright
    } else {
        quantile(&mut values, 0.95)
    } - 0.03;
    if separator(w, h, |x, y| at(x, y) >= clear)
        || separator(h, w, |y, x| at(x, y) >= clear)
        || !coherent(w, h, at)
        || (!enclosed && !textured(w, h, at))
    {
        return None;
    }

    let point = |x, y| {
        let area = capture.area;
        [
            f64::from(area.x) + (ox + 3 * x) as f64 / stride as f64 * f64::from(area.width),
            f64::from(area.y) + (oy + 3 * y) as f64 / rows as f64 * f64::from(area.height),
        ]
    };
    Some(Interior {
        picture: [
            point(xs.start, ys.start),
            point(xs.end, ys.start),
            point(xs.end, ys.end),
            point(xs.start, ys.end),
        ],
        high: patch_highs(capture, w, h, |x, y| patch(xs.start + x, ys.start + y)),
    })
}

// Look for sustained bands between near-black and clear transmission.
// Keep the envelope of runs at least 1.5% long, then inset by 2.5% per side.
fn span(
    length: usize,
    across: usize,
    bright: f32,
    sample: impl Fn(usize, usize) -> f32,
) -> Option<Range<usize>> {
    let mut line = vec![0.; across];
    let min_run = (15 * length).div_ceil(1000);
    let mut start = None;
    let mut end = 0;
    let mut run = 0;
    for i in 0..length {
        for (j, value) in line.iter_mut().enumerate() {
            *value = sample(i, j);
        }
        let median = quantile(&mut line, 0.5);
        if median > bright - 4. && median < bright - 0.06 {
            run += 1;
            if run >= min_run {
                start.get_or_insert(i + 1 - run);
                end = i + 1;
            }
        } else {
            run = 0;
        }
    }

    let margin = length.div_ceil(40);
    let start = start? + margin;
    (end >= start + margin + DETAIL).then(|| start..end - margin)
}

// A bright strip can separate neighbouring pictures. Trace paths one line
// at a time, allowing one cell of drift and requiring a bright neighbour.
fn separator(width: usize, height: usize, bright: impl Fn(usize, usize) -> bool) -> bool {
    let mut previous = vec![true; width];
    let mut next = vec![false; width];
    for y in 0..height {
        let mut any = false;
        for x in 1..width - 1 {
            next[x] = (previous[x - 1] || previous[x] || previous[x + 1])
                && bright(x, y)
                && (bright(x - 1, y) || bright(x + 1, y));
            any |= next[x];
        }
        if !any {
            return false;
        }
        std::mem::swap(&mut previous, &mut next);
        next[0] = false;
        next[width - 1] = false;
    }
    true
}

// Unlike independent noise, picture variation should be stronger over
// half the window than between immediately adjacent samples.
fn coherent(width: usize, height: usize, at: impl Fn(usize, usize) -> f32) -> bool {
    let mut local = 0.;
    let mut distant = 0.;
    for y in 0..height - 1 {
        for x in 0..width - 1 {
            let value = at(x, y);
            local += (value - at(x + 1, y)).abs() + (value - at(x, y + 1)).abs();
            distant += (value - at((x + width / 2) % width, y)).abs()
                + (value - at(x, (y + height / 2) % height)).abs();
        }
    }
    local < 0.75 * distant
}

// Smooth ramps and a few field boundaries can be coherent too. Require
// curvature at more than 12% of the inner 30x30 sites after local averaging.
fn textured(width: usize, height: usize, at: impl Fn(usize, usize) -> f32) -> bool {
    let mut detail = [[0.; DETAIL]; DETAIL];
    for (j, row) in detail.iter_mut().enumerate() {
        let y = j * (height - 1) / DETAIL;
        for (i, value) in row.iter_mut().enumerate() {
            let x = i * (width - 1) / DETAIL;
            *value = 0.25 * (at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1));
        }
    }

    let mut textured = 0;
    for y in 1..DETAIL - 1 {
        for x in 1..DETAIL - 1 {
            let centre = 2. * detail[y][x];
            let xx = (detail[y][x - 1] + detail[y][x + 1] - centre).abs();
            let yy = (detail[y - 1][x] + detail[y + 1][x] - centre).abs();
            textured += usize::from(xx.max(yy) > 0.12);
        }
    }
    textured > 108
}

fn patch_highs(
    capture: &Capture,
    width: usize,
    height: usize,
    patch: impl Fn(usize, usize) -> usize,
) -> [[f64; 4]; 3] {
    // Take one patch per bin, then sample four ranks evenly across the
    // brightest 1% of patch medians, independently for each channel.
    let nx = width.min(64);
    let ny = height.min(64);
    let stride = capture.size[0] as usize;
    let mut channels: [Vec<f32>; 3] = std::array::from_fn(|_| Vec::with_capacity(nx * ny));
    for j in 0..ny {
        let y = (2 * j + 1) * height / (2 * ny);
        for i in 0..nx {
            let x = (2 * i + 1) * width / (2 * nx);
            let start = patch(x, y);
            for (channel, medians) in channels.iter_mut().enumerate() {
                let mut samples: [f32; 9] =
                    std::array::from_fn(|k| capture.rgb[start + k / 3 * stride + k % 3][channel]);
                medians.push(quantile(&mut samples, 0.5));
            }
        }
    }
    channels.map(|mut medians| {
        [0.99875, 0.99625, 0.99375, 0.99125]
            .map(|rank| f64::from(quantile(&mut medians, rank).max(0.)).log2())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: [f32; 3] = [65536., 4096., 0.125];

    fn capture(mut light: impl FnMut(usize, usize) -> f32) -> Capture {
        let (mut capture, _, _) =
            super::super::tests::fixture([320, 244], [0., 320., 0., 244.], None, false);
        capture.area = [11, 17, 960, 1220].into();
        for (i, rgb) in capture.rgb.iter_mut().enumerate() {
            let transmission = light(i % 320, i / 320);
            *rgb = CLEAR.map(|v| v * transmission);
        }
        capture
    }

    fn texture(x: usize, y: usize) -> f32 {
        let (x, y) = (x as f32, y as f32);
        0.44 + 0.1
            * ((0.15 * x + 0.21 * y).sin()
                + (0.19 * x - 0.08 * y).cos()
                + (0.07 * x + 0.13 * y).cos())
    }

    #[test]
    fn inset_uses_whole_patches_and_independent_source_scales() {
        let framed = capture(|x, y| {
            if (25..295).contains(&x) && (20..224).contains(&y) {
                texture(x, y)
            } else {
                1.
            }
        });
        let interior = observe(&framed).unwrap();
        // Both picture edges lie on patch boundaries. The safety margin
        // removes three more columns and two rows before source mapping.
        let expected = [[113., 147.], [869., 147.], [869., 1107.], [113., 1107.]];
        for (point, expected) in interior.picture.into_iter().zip(expected) {
            for axis in 0..2 {
                assert!((point[axis] - expected[axis]).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn unframed_texture_but_not_smooth_fields_or_independent_noise_supports_sampling() {
        assert!(observe(&capture(texture)).is_some());
        assert!(observe(&capture(|_, _| 0.5)).is_none());
        assert!(observe(&capture(|x, y| 0.25 + (x + y) as f32 / 1000.)).is_none());

        let mut state = 42u32;
        let noise = capture(|_, _| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            0.25 + 0.5 * (state as f32 / u32::MAX as f32)
        });
        assert!(observe(&noise).is_none());
    }

    #[test]
    fn an_enclosing_plateau_supports_a_smooth_picture_but_not_a_split_frame() {
        for split in [true, false] {
            let frame = capture(|x, y| {
                if (30..290).contains(&x)
                    && (30..214).contains(&y)
                    && !(split && (150..170).contains(&x))
                {
                    0.1 + (x + y) as f32 / 1000.
                } else {
                    1.
                }
            });
            assert_eq!(observe(&frame).is_some(), !split);
        }
    }

    #[test]
    fn small_black_or_bare_light_intrusions_disqualify_an_otherwise_textured_picture() {
        for intrusion in [0., 3.] {
            let photo = capture(|x, y| {
                if (100..115).contains(&x) && (100..115).contains(&y) {
                    intrusion
                } else {
                    texture(x, y)
                }
            });
            assert!(observe(&photo).is_none());
        }
    }

    #[test]
    fn a_crossing_clear_strip_in_either_direction_splits_the_window() {
        for vertical in [true, false] {
            for crossing in [true, false] {
                let split = capture(|x, y| {
                    let (across, along) = if vertical { (x, y) } else { (y, x) };
                    let edge = 110 + along / 12;
                    if (edge..edge + 12).contains(&across) && (crossing || along < 150) {
                        1.
                    } else {
                        texture(x, y)
                    }
                });
                assert_eq!(observe(&split).is_none(), crossing);
            }
        }
    }

    #[test]
    fn sustained_excess_in_one_channel_can_contradict_several_edges() {
        let mut photo = capture(texture);
        let base = |ratio: f64| {
            let mut mean = CLEAR.map(|v| f64::from(v).log2());
            mean[2] -= ratio.log2();
            Base {
                mean,
                spread: [0.125; 3],
            }
        };
        // One bright site in every 3x3 patch is not a bright patch.
        for row in photo
            .rgb
            .as_chunks_mut::<320>()
            .0
            .iter_mut()
            .skip(2)
            .step_by(3)
        {
            for pixel in row.iter_mut().skip(1).step_by(3) {
                pixel[2] = CLEAR[2];
            }
        }
        assert_eq!(observe(&photo).unwrap().penalty(&base(1.5)), 0.);

        // A small group of bright patches reaches only part of the upper tail.
        let mut brighten = |side: usize| {
            for y in 80..80 + side {
                for x in 120..120 + side {
                    photo.rgb[y * 320 + x][2] = CLEAR[2];
                }
            }
            observe(&photo).unwrap()
        };
        let sparse = brighten(15).penalty(&base(2.));
        assert!(sparse > 0. && sparse < 4.);

        let interior = brighten(50);
        assert_eq!(interior.penalty(&base(1.1)), 0.);
        let weak = interior.penalty(&base(1.3));
        assert!(weak > 0. && weak < 1.);
        assert!(interior.penalty(&base(1.5)) > 2.);
        assert_eq!(interior.penalty(&base(2.)), 4.);
    }
}
