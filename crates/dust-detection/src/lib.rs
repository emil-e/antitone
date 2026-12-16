//! Nominate and score dark marks in native-resolution, scene-linear AP1 transmission.
use rayon::prelude::*;
mod features;
mod filter;
mod model;
mod peaks;
#[cfg(feature = "search")]
pub mod search;
#[cfg(any(feature = "search", test))]
mod strand;
mod surround;

// Round below the inclusive calibration boundary so last-bit differences cannot drop it.
pub const CALIBRATED_SCORE: f64 = 3.83906;

#[derive(Debug)]
pub struct Suggestion {
    pub point: [u32; 2],
    pub score: f64,
}
/// A nominated source location and the measurements used for fitting or inference.
pub struct Candidate {
    pub point: [u32; 2],
    features: Vec<f32>,
}

impl Candidate {
    pub fn features(&self) -> &[f32] {
        &self.features
    }
}

/// Coordinates refer to the supplied raster, before orientation. Read contiguous rows on
/// demand so a developed scan need not also exist as a second full RGB raster.
pub fn candidates(
    size: [u32; 2],
    corners: [[f64; 2]; 4],
    read: impl Fn([u32; 2], &mut [[f32; 3]]) -> Result<(), String> + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<Candidate>, String> {
    if !corners.iter().flatten().all(|v| v.is_finite()) {
        return Err("Nonfinite dust search crop".into());
    }
    if cancelled() {
        return Err("Cancelled".into());
    }
    let bounds = |axis: usize, ceil: bool| {
        let v = corners.map(|c| c[axis]);
        if ceil {
            v.into_iter().fold(f64::NEG_INFINITY, f64::max).ceil()
        } else {
            v.into_iter().fold(f64::INFINITY, f64::min).floor()
        }
        .clamp(0., f64::from(size[axis])) as u32
    };
    let origin = [bounds(0, false), bounds(1, false)];
    let [w, h] = std::array::from_fn(|i| (bounds(i, true) - origin[i]) as usize);
    if w <= 128 || h <= 128 {
        return Ok(Vec::new());
    }
    let local = corners.map(|c| [c[0] - f64::from(origin[0]), c[1] - f64::from(origin[1])]);
    let mut green = vec![0.; w.checked_mul(h).ok_or("Dust search raster too large")?];
    green.par_chunks_mut(w).enumerate().try_for_each_init(
        || vec![[0.; 3]; w],
        |row, (y, output)| -> Result<(), String> {
            if cancelled() {
                return Err("Cancelled".into());
            }
            read([origin[0], origin[1] + y as u32], row)?;
            for (value, rgb) in output.iter_mut().zip(row) {
                if !rgb.iter().all(|v| v.is_finite()) {
                    return Err("Nonfinite dust search input".into());
                }
                *value = (rgb[1] * 65535.).clamp(1., 65535.).ln();
            }
            Ok(())
        },
    )?;
    let peaks = peaks::nominate(green, [w, h], local, &cancelled)?;
    peaks
        .into_par_iter()
        .map_init(
            || (surround::Surround::new(), Vec::new()),
            |(context, pixels), (i, _)| {
                if cancelled() {
                    return Err("Cancelled".into());
                }
                let (x, y) = (i % w, i / w);
                let half = surround::SIDE / 2;
                let left = x.saturating_sub(half);
                let top = y.saturating_sub(half);
                let right = (x + half + 1).min(w);
                let bottom = (y + half + 1).min(h);
                let pitch = right - left;
                pixels.resize(pitch * (bottom - top), [0.; 3]);
                for (dy, row) in pixels.chunks_exact_mut(pitch).enumerate() {
                    read(
                        [origin[0] + left as u32, origin[1] + (top + dy) as u32],
                        row,
                    )?;
                }
                let pixel = |dx: i32, dy: i32| {
                    let u = x.saturating_add_signed(dx as isize).clamp(left, right - 1);
                    let v = y.saturating_add_signed(dy as isize).clamp(top, bottom - 1);
                    pixels[(v - top) * pitch + u - left]
                };
                let mut features = features::describe(pixel);
                context.describe(
                    [x, y],
                    [w, h],
                    |dx, dy| pixel(dx, dy)[1].max(1e-6).ln(),
                    &mut features,
                );
                Ok(Candidate {
                    point: [origin[0] + x as u32, origin[1] + y as u32],
                    features,
                })
            },
        )
        .collect()
}

pub fn rank(candidates: &[Candidate], minimum: f64) -> Vec<Suggestion> {
    let mut points: Vec<_> = candidates
        .iter()
        .map(|c| Suggestion {
            point: c.point,
            score: model::score(&c.features),
        })
        .filter(|s| s.score >= minimum)
        .collect();
    points.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut found: Vec<Suggestion> = Vec::new();
    for p in points {
        if found.iter().all(|other| {
            let dx = p.point[0].abs_diff(other.point[0]);
            let dy = p.point[1].abs_diff(other.point[1]);
            dx > 32 || dy > 32 || dx * dx + dy * dy > 32 * 32
        }) {
            found.push(p);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotated_crop_admits_native_centres_but_not_its_bounding_box_corners() {
        let size = [600, 400];
        let crop = [[300., 0.], [500., 200.], [300., 400.], [100., 200.]];
        let spots = [[301, 197], [168, 69]];
        let found = candidates(
            size,
            crop,
            |[x, y], row| {
                for (i, p) in row.iter_mut().enumerate() {
                    *p = if spots.contains(&[x + i as u32, y]) {
                        [0.01; 3]
                    } else {
                        [0.3; 3]
                    };
                }
                Ok(())
            },
            || false,
        )
        .unwrap();
        assert_eq!(
            rank(&found, f64::NEG_INFINITY)
                .iter()
                .map(|s| s.point)
                .collect::<Vec<_>>(),
            [spots[0]]
        );
    }
    #[test]
    fn matching_neighbours_lower_the_rank_of_otherwise_identical_dark_spots() {
        let sites = [[121_u32, 151_u32], [355, 151], [424, 151]];
        let found = candidates(
            [560, 300],
            [[0., 0.], [560., 0.], [560., 300.], [0., 300.]],
            |[start, y], row| {
                for (i, p) in row.iter_mut().enumerate() {
                    let x = start + i as u32;
                    let radius_squared = sites
                        .iter()
                        .map(|q| x.abs_diff(q[0]).pow(2) + y.abs_diff(q[1]).pow(2))
                        .min()
                        .unwrap();
                    *p = [0.4 * (-0.8 * (-(radius_squared as f32) / 23.).exp()).exp(); 3];
                }
                Ok(())
            },
            || false,
        )
        .unwrap();
        let scored = rank(&found, f64::NEG_INFINITY);
        assert_eq!(scored.len(), 3);
        assert_eq!(scored[0].point, sites[0]);
        assert!(scored[0].score > scored[1].score);
    }

    #[test]
    fn cancellation_during_transmission_read_stops_nomination() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let stop = AtomicBool::new(false);
        let result = candidates(
            [256, 256],
            [[0., 0.], [256., 0.], [256., 256.], [0., 256.]],
            |_, row| {
                row.fill([0.3; 3]);
                stop.store(true, Ordering::Relaxed);
                Ok(())
            },
            || stop.load(Ordering::Relaxed),
        );
        assert_eq!(result.err().as_deref(), Some("Cancelled"));
    }

    #[test]
    fn small_or_cancelled_search_does_not_read_pixels() {
        let crop = [[0., 0.], [500., 0.], [500., 400.], [0., 400.]];
        assert!(
            candidates([100, 400], crop, |_, _| panic!(), || false)
                .unwrap()
                .is_empty()
        );
        assert!(candidates([500, 400], crop, |_, _| panic!(), || true).is_err());
    }
}
