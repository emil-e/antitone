use crate::filter;
use rayon::prelude::*;

pub(super) fn nominate(
    g: Vec<f32>,
    [w, h]: [usize; 2],
    corners: [[f64; 2]; 4],
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<(usize, f32)>, &'static str> {
    let mut hp = filter::gaussian(&g, w, 8., 32);
    if cancelled() {
        return Err("Cancelled");
    }
    let fine = filter::gaussian(&g, w, 1.6, 6);
    drop(g);
    hp.par_iter_mut().zip(fine).for_each(|(v, s)| *v -= s);
    let energy: Vec<_> = hp.par_iter().map(|v| v * v).collect();
    if cancelled() {
        return Err("Cancelled");
    }
    let denom = filter::gaussian(&energy, w, 20., 80);
    drop(energy);
    // Exclude the frame edge and marks too close to the crop boundary.
    let mut mask = vec![false; w * h];
    let edges = (0..4)
        .map(|i| (corners[i], corners[(i + 1) % 4]))
        .collect::<Vec<_>>();
    let signed_area = edges
        .iter()
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum::<f64>();
    if signed_area == 0. {
        return Ok(Vec::new());
    }
    let sign = signed_area.signum();
    mask.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if !(64..h - 64).contains(&y) {
            return;
        }
        for (x, on) in row.iter_mut().enumerate().take(w - 64).skip(64) {
            *on = edges.iter().all(|(a, b)| {
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                sign * (dx * (y as f64 - a[1]) - dy * (x as f64 - a[0]))
                    >= 8. * (dx.abs() + dy.abs())
            });
        }
    });
    hp.par_iter_mut()
        .zip(denom)
        .zip(mask)
        .for_each(|((v, n), on)| {
            *v = if on {
                *v / (0.012 + n.max(0.).sqrt())
            } else {
                f32::NEG_INFINITY
            }
        });
    let mut peaks: Vec<_> = hp
        .par_iter()
        .enumerate()
        .filter_map(|(i, &s)| {
            if s <= 1. {
                return None;
            }
            let (x, y) = (i % w, i / w);
            for row in y - 20..=y + 20 {
                if hp[row * w + x - 20..=row * w + x + 20]
                    .iter()
                    .any(|&v| v > s)
                {
                    return None;
                }
            }
            Some((i, s))
        })
        .collect();
    peaks.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let start = peaks.len().saturating_sub(1200);
    Ok(peaks.split_off(start))
}
