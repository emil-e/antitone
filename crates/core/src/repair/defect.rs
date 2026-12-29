//! Fit a repair mask around a reviewed location in native-pixel log transmission.

mod skirt;
use super::{RepairMask, mask_within_budget};
use crate::geometry::SourceRegion;

const MARGIN: usize = 4;
const BACKGROUND_RADIUS: usize = 12;

/// Start at the reviewed source pixel. Read beyond the thumbnail only in the
/// directions where the component still needs context. The mask is returned
/// whole, never clipped to a read window or split into independent donors.
/// Each read supplies row-major log camera light; a failed read is distinct
/// from a successfully inspected seed with no bounded mask.
pub fn fit_defect_mask<E>(
    source: SourceRegion,
    seed: [u32; 2],
    mut read: impl FnMut(SourceRegion, &mut [f32]) -> Result<(), E>,
) -> Result<Option<RepairMask>, E> {
    let [x, y] = seed;
    if source.validate().is_err()
        || !(source.x..source.right()).contains(&x)
        || !(source.y..source.bottom()).contains(&y)
    {
        return Ok(None);
    }
    let mut left = x.saturating_sub(96).max(source.x);
    let mut top = y.saturating_sub(96).max(source.y);
    let mut right = x.saturating_add(97).min(source.right());
    let mut bottom = y.saturating_add(97).min(source.bottom());
    loop {
        let w = right - left;
        let h = bottom - top;
        // Bound temporary inspection, separately from the healer's tighter
        // budget on the final, tightly cropped mask and its donor context.
        if u64::from(w) * u64::from(h) > 1024 * 1024 {
            return Ok(None);
        }
        let mut pixels = vec![0.; w as usize * h as usize];
        let region = SourceRegion::from([left, top, w, h]);
        read(region, &mut pixels)?;
        let Some(window) = fit_window(region, &pixels, seed) else {
            return Ok(None);
        };
        match window {
            Window::Closed(mask) => return Ok(Some(mask)),
            Window::Open {
                west,
                north,
                east,
                south,
            } => {
                if (west && left == source.x)
                    || (north && top == source.y)
                    || (east && right == source.right())
                    || (south && bottom == source.bottom())
                {
                    return Ok(None);
                }
                if west {
                    left = left.saturating_sub(w / 2 + 1).max(source.x);
                }
                if north {
                    top = top.saturating_sub(h / 2 + 1).max(source.y);
                }
                if east {
                    right = right.saturating_add(w / 2 + 1).min(source.right());
                }
                if south {
                    bottom = bottom.saturating_add(h / 2 + 1).min(source.bottom());
                }
            }
        }
    }
}

enum Window {
    Closed(RepairMask),
    Open {
        west: bool,
        north: bool,
        east: bool,
        south: bool,
    },
}

fn fit_window(region: SourceRegion, log_light: &[f32], seed: [u32; 2]) -> Option<Window> {
    let (w, h) = (region.width as usize, region.height as usize);
    let x = (seed[0] - region.x) as usize;
    let y = (seed[1] - region.y) as usize;
    if !log_light.iter().all(|v| v.is_finite()) {
        return None;
    }

    // Subtract a local background so film density and a gradual illumination
    // change don't dictate the outline. Estimate noise on this film patch.
    let stride = w + 1;
    let mut summed = vec![0.0_f64; stride * (h + 1)];
    for (row, pixels) in log_light.chunks_exact(w).enumerate() {
        let mut sum = 0.0;
        for (col, value) in pixels.iter().enumerate() {
            sum += f64::from(*value);
            summed[(row + 1) * stride + col + 1] = summed[row * stride + col + 1] + sum;
        }
    }
    let mut residual = Vec::with_capacity(w * h);
    for row in 0..h {
        for col in 0..w {
            let (left, top) = (
                col.saturating_sub(BACKGROUND_RADIUS),
                row.saturating_sub(BACKGROUND_RADIUS),
            );
            let (right, bottom) = (
                (col + BACKGROUND_RADIUS + 1).min(w),
                (row + BACKGROUND_RADIUS + 1).min(h),
            );
            let sum = summed[bottom * stride + right]
                - summed[top * stride + right]
                - summed[bottom * stride + left]
                + summed[top * stride + left];
            let mean = sum / ((right - left) * (bottom - top)) as f64;
            residual.push(mean as f32 - log_light[row * w + col]);
        }
    }
    let mut deviations: Vec<_> = residual.iter().map(|value| value.abs()).collect();
    let median = deviations.len() / 2;
    let noise = *deviations.select_nth_unstable_by(median, f32::total_cmp).1 * 1.4826;
    let peak = (y.saturating_sub(3)..=(y + 3).min(h - 1))
        .flat_map(|row| (x.saturating_sub(3)..=(x + 3).min(w - 1)).map(move |col| row * w + col))
        .max_by(|a, b| residual[*a].total_cmp(&residual[*b]))?;
    if residual[peak] < (noise * 4.0).max(0.025) {
        return None;
    }

    let threshold = (0.18 * residual[peak]).max(1.7 * noise).max(0.01);
    let mut selected = vec![false; w * h];
    selected[peak] = true;
    let mut stack = vec![peak];
    let mut min = [w, h];
    let mut max = [0, 0];
    while let Some(index) = stack.pop() {
        let (col, row) = (index % w, index / w);
        min = [min[0].min(col), min[1].min(row)];
        max = [max[0].max(col), max[1].max(row)];
        for v in row.saturating_sub(1)..=(row + 1).min(h - 1) {
            for u in col.saturating_sub(1)..=(col + 1).min(w - 1) {
                let other = v * w + u;
                if !selected[other] && residual[other] >= threshold {
                    selected[other] = true;
                    stack.push(other);
                }
            }
        }
    }
    let west = min[0] < BACKGROUND_RADIUS;
    let north = min[1] < BACKGROUND_RADIUS;
    let east = max[0] + BACKGROUND_RADIUS >= w;
    let south = max[1] + BACKGROUND_RADIUS >= h;
    if west || north || east || south {
        return Some(Window::Open {
            west,
            north,
            east,
            south,
        });
    }
    skirt::extend(&summed, w, h, peak, &mut selected, &mut min, &mut max);
    let [left, top] = min.map(|v| v - MARGIN);
    let [right, bottom] = max.map(|v| v + MARGIN);
    let width = right - left + 1;
    let size = [width as u32, (bottom - top + 1) as u32];
    if !mask_within_budget(size, 0) {
        return None;
    }
    let mut bits = vec![false; width * size[1] as usize];
    for (i, _) in selected.iter().enumerate().filter(|(_, on)| **on) {
        let (cx, cy) = (i % w - left, i / w - top);
        for row in cy - MARGIN..=cy + MARGIN {
            let dy = row.abs_diff(cy);
            let radius = (MARGIN * MARGIN - dy * dy).isqrt();
            bits[row * width + cx - radius..=row * width + cx + radius].fill(true);
        }
    }
    RepairMask::new([region.x + left as u32, region.y + top as u32], size, bits)
        .ok()
        .map(Window::Closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGION: SourceRegion = SourceRegion {
        x: 100,
        y: 200,
        width: 65,
        height: 65,
    };

    fn fit_defect_mask(
        region: SourceRegion,
        seed: [u32; 2],
        light: impl Fn([u32; 2]) -> f32,
    ) -> Option<RepairMask> {
        super::fit_defect_mask(region, seed, |window, values| {
            for (i, pixel) in values.iter_mut().enumerate() {
                *pixel = light([
                    window.x + i as u32 % window.width,
                    window.y + i as u32 / window.width,
                ]);
            }
            Ok::<_, ()>(())
        })
        .unwrap()
    }

    fn fit(region: SourceRegion, light: &[f32], seed: [u32; 2]) -> Option<RepairMask> {
        fit_defect_mask(region, seed, |[x, y]| {
            light[((y - region.y) * region.width + x - region.x) as usize]
        })
    }

    #[test]
    fn expanding_a_strand_preserves_a_failed_read_instead_of_reporting_no_mask() {
        let area = SourceRegion::from([40, 25, 800, 400]);
        let mut reads = 0;
        let result = super::fit_defect_mask(area, [300, 200], |region, pixels| {
            reads += 1;
            if reads > 1 {
                return Err("unavailable extension");
            }
            let width = region.width as usize;
            let row = (200 - region.y) as usize;
            pixels[row * width..(row + 1) * width].fill(-0.4);
            Ok(())
        });
        assert_eq!(result, Err("unavailable extension"));
    }

    #[test]
    fn reaches_both_ends_of_a_thin_strand_beyond_the_thumbnail() {
        let source = SourceRegion::from([100, 200, 1500, 170]);
        let mask = fit_defect_mask(source, [340, 281], |[x, y]| {
            if (200..=1280).contains(&x) && y.abs_diff(280 + ((x / 60) % 2)) <= 1 {
                0.6
            } else {
                1.0
            }
        })
        .unwrap();
        assert!(mask.contains([196, 280]) && mask.contains([1284, 281]));
        assert!(!mask.contains([500, 290]));
    }

    #[test]
    fn follows_a_bent_fiber_with_margin_without_filling_its_box() {
        let mut light = vec![1.0; 65 * 65];
        for x in 14..38 {
            light[20 * 65 + x] = 0.6;
        }
        for y in 20..46 {
            light[y * 65 + 38] = 0.6;
        }
        light[30 * 65 + 26] = 0.5;
        let mask = fit(REGION, &light, [125, 220]).unwrap();
        assert!(mask.contains([114, 219]) && mask.contains([139, 245]));
        assert!(!mask.contains([126, 230]));
    }

    #[test]
    fn low_contrast_or_a_line_leaving_the_patch_is_not_a_closed_defect() {
        let mut light = vec![0.9; 65 * 65];
        assert!(fit(REGION, &light, [132, 232]).is_none());
        light[32 * 65..33 * 65].fill(0.5);
        assert!(fit(REGION, &light, [132, 232]).is_none());
    }

    #[test]
    fn includes_the_translucent_body_next_to_an_opaque_core_but_not_a_separate_spot() {
        let mask = fit_defect_mask(SourceRegion::from([0, 0, 200, 200]), [90, 95], |[x, y]| {
            if x.abs_diff(90) <= 5 && y.abs_diff(95) <= 5 {
                0.4
            } else if (x.abs_diff(101)).pow(2) + (y.abs_diff(100)).pow(2) <= 19 * 19
                || (x.abs_diff(138) <= 2 && y.abs_diff(100) <= 2)
            {
                0.85
            } else {
                1.0
            }
        })
        .unwrap();
        assert!(mask.contains([120, 100]));
        assert!(!mask.contains([138, 100]));
    }

    #[test]
    fn isolates_a_spot_from_nearby_marks_on_a_sloping_background() {
        let mut light: Vec<_> = (0..65 * 65)
            .map(|p| 1.5 + (p % 65) as f32 * 0.002)
            .collect();
        for y in 29..34 {
            for x in 24..29 {
                light[y * 65 + x] -= 0.4;
            }
        }
        light[32 * 65 + 35] -= 0.6;
        let mask = fit(REGION, &light, [127, 231]).unwrap();
        assert!(mask.contains([120, 231]) && mask.contains([132, 231]));
        assert!(!mask.contains([135, 232]));
    }
}
