use super::{Candidate, features, peaks, surround};
use rayon::prelude::*;

/// Spot measurements with the crop-local camera contrast used by strand scoring.
#[derive(Default)]
pub struct Nomination {
    pub candidates: Vec<Candidate>,
    pub origin: [u32; 2],
    pub size: [usize; 2],
    /// Sparse log camera RGB samples, collected on the crop's 37-cell lattice.
    pub samples: [Vec<f64>; 3],
}

pub(super) fn band_rows(width: usize) -> usize {
    (1024 * 1024 / width).max(1)
}

/// Read native-resolution camera light in row-major rectangles (origin, size).
/// Source, crop corners and returned candidate points share a zero-based frame.
/// The supplied transform maps uncorrected camera light to scene-linear AP1.
pub fn nominate(
    size: [u32; 2],
    corners: [[f64; 2]; 4],
    read: impl Fn([u32; 2], [u32; 2]) -> Result<Vec<[f32; 4]>, String>,
    ap1: impl Fn([f32; 4]) -> [f32; 3] + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Nomination, String> {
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
        return Ok(Nomination::default());
    }
    let local = corners.map(|c| [c[0] - f64::from(origin[0]), c[1] - f64::from(origin[1])]);
    let read = |origin, size: [u32; 2]| {
        let pixels = read(origin, size)?;
        if pixels.len() != size[0] as usize * size[1] as usize {
            return Err("Dust readback differs from requested region".to_string());
        }
        Ok(pixels)
    };
    // Keep only log green and sparse contrast samples between passes.
    let mut green = vec![0.; w.checked_mul(h).ok_or("Dust search raster too large")?];
    let mut samples: [Vec<f64>; 3] = Default::default();
    let rows = band_rows(w);
    for (band, output) in green.chunks_mut(w * rows).enumerate() {
        if cancelled() {
            return Err("Cancelled".into());
        }
        let top = band * rows;
        let pixels = read(
            [origin[0], origin[1] + top as u32],
            [w as u32, (output.len() / w) as u32],
        )?;
        for row in (top..top + output.len() / w).filter(|v| v % 37 == 0) {
            for x in (0..w).step_by(37) {
                let rgb = pixels[(row - top) * w + x];
                for (s, c) in samples.iter_mut().zip(rgb) {
                    s.push(f64::from(c).max(1e-8).ln());
                }
            }
        }
        output
            .par_iter_mut()
            .zip_eq(&pixels)
            .try_for_each(|(value, &camera)| {
                let rgb = ap1(camera);
                if !rgb.iter().all(|v| v.is_finite()) {
                    return Err("Nonfinite dust search input");
                }
                *value = (rgb[1] * 65535.).clamp(1., 65535.).ln();
                Ok(())
            })?;
    }
    if cancelled() {
        return Err("Cancelled".into());
    }
    let peaks = peaks::nominate(green, [w, h], local, &cancelled)?;
    let candidates = describe(peaks, origin, [w, h], read, ap1, cancelled)?;
    Ok(Nomination {
        candidates,
        origin,
        size: [w, h],
        samples,
    })
}

// A busy scan can nominate 1,200 peaks. Share one readback among neighbouring
// peaks, including their full surround, then restore nomination order for ranking.
fn describe(
    peaks: Vec<(usize, f32)>,
    origin: [u32; 2],
    [w, h]: [usize; 2],
    read: impl Fn([u32; 2], [u32; 2]) -> Result<Vec<[f32; 4]>, String>,
    ap1: impl Fn([f32; 4]) -> [f32; 3] + Sync,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<Candidate>, String> {
    // A block plus the surrounding halo fits in one 1024² readback.
    const SIDE: usize = 768;
    const HALF: usize = surround::SIDE / 2;
    let mut groups = std::collections::BTreeMap::new();
    for (index, (position, _)) in peaks.into_iter().enumerate() {
        let x = position % w;
        let y = position / w;
        groups
            .entry([y / SIDE, x / SIDE])
            .or_insert_with(Vec::new)
            .push((index, [x, y]));
    }
    let mut ordered = Vec::new();
    for points in groups.values() {
        if cancelled() {
            return Err("Cancelled".into());
        }
        let bounds = |axis: usize, limit: usize| {
            let coords = points.iter().map(|(_, point)| point[axis]);
            let first = coords.clone().min().unwrap().saturating_sub(HALF);
            let end = (coords.max().unwrap() + HALF + 1).min(limit);
            (first, end)
        };
        let (left, right) = bounds(0, w);
        let (top, bottom) = bounds(1, h);
        let pitch = right - left;
        let camera = read(
            [origin[0] + left as u32, origin[1] + top as u32],
            [pitch as u32, (bottom - top) as u32],
        )?;
        let pixels = camera.into_par_iter().map(&ap1).collect::<Vec<_>>();
        let batch = points
            .par_iter()
            .map_init(surround::Surround::new, |context, &(index, [x, y])| {
                if cancelled() {
                    return Err("Cancelled".into());
                }
                let pixel = |dx: i32, dy: i32| {
                    let u = x.saturating_add_signed(dx as isize).min(w - 1);
                    let v = y.saturating_add_signed(dy as isize).min(h - 1);
                    pixels[(v - top) * pitch + u - left]
                };
                let mut features = features::describe(pixel);
                context.describe(
                    [x, y],
                    [w, h],
                    |dx, dy| pixel(dx, dy)[1].max(1e-6).ln(),
                    &mut features,
                );
                Ok((
                    index,
                    Candidate {
                        point: [origin[0] + x as u32, origin[1] + y as u32],
                        features,
                    },
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        ordered.extend(batch);
    }
    ordered.sort_unstable_by_key(|(index, _)| *index);
    Ok(ordered
        .into_iter()
        .map(|(_, candidate)| candidate)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbouring_peaks_share_bounded_reads_without_changing_their_order_or_features() {
        const WIDTH: usize = 3000;
        let peaks = [[1800, 900], [860, 850], [65, 65], [1510, 1510]];
        let reads = std::cell::Cell::new(0);
        let extract = |points: &[[usize; 2]]| {
            describe(
                points.iter().map(|[x, y]| (x + WIDTH * y, 1.)).collect(),
                [13, 27],
                [WIDTH, 1800],
                |[x, y], [w, h]| {
                    assert!(w * h <= 1024 * 1024);
                    reads.set(reads.get() + 1);
                    Ok((y..y + h)
                        .flat_map(|v| {
                            (x..x + w).map(move |u| [((u * 37 + v * 17) % 211 + 1) as f32; 4])
                        })
                        .collect())
                },
                |[r, g, b, _]| [r, g, b],
                || false,
            )
            .unwrap()
        };
        let grouped = extract(&peaks);
        assert_eq!(reads.get(), 3);
        assert_eq!(grouped.len(), peaks.len());
        for (point, candidate) in peaks.into_iter().zip(grouped) {
            let single = extract(&[point]).pop().unwrap();
            assert_eq!(candidate.point, single.point);
            assert_eq!(candidate.features, single.features);
        }
    }
}
