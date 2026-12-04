use rayon::prelude::*;

pub(super) fn reflect(i: isize, n: usize) -> usize {
    let k = i.rem_euclid(2 * n as isize) as usize;
    if k < n { k } else { 2 * n - 1 - k }
}

/// Separable Gaussian with half-sample symmetric extension. Accumulate in double
/// precision and round after each axis, as in the detector's SciPy filters.
pub(super) fn gaussian(data: &[f32], w: usize, sigma: f64, r: usize) -> Vec<f32> {
    let h = data.len() / w;
    let mut weights: Vec<_> = (0..=2 * r)
        .map(|k| (-0.5 * ((k as f64 - r as f64) / sigma).powi(2)).exp())
        .collect();
    let sum: f64 = weights.iter().sum();
    for k in &mut weights {
        *k /= sum;
    }
    let mut temp = vec![0.; data.len()];
    let mut out = vec![0.; data.len()];
    let vertical = |y: usize, dst: &mut [f32]| {
        let mut accum = vec![0f64; w];
        for (k, &a) in weights.iter().enumerate() {
            let row = reflect(y as isize + k as isize - r as isize, h) * w;
            for (v, &s) in accum.iter_mut().zip(&data[row..row + w]) {
                *v += f64::from(s) * a;
            }
        }
        for (v, s) in dst.iter_mut().zip(accum) {
            *v = s as f32;
        }
    };
    let horizontal = |src: &[f32], dst: &mut [f32]| {
        let mut padded = Vec::with_capacity(w + 2 * r);
        padded.extend((1..=r).rev().map(|x| src[reflect(-(x as isize), w)]));
        padded.extend_from_slice(src);
        padded.extend((w..w + r).map(|x| src[reflect(x as isize, w)]));
        let mut accum = vec![0f64; w];
        for (k, &a) in weights.iter().enumerate() {
            for (v, &s) in accum.iter_mut().zip(&padded[k..k + w]) {
                *v += f64::from(s) * a;
            }
        }
        for (v, s) in dst.iter_mut().zip(accum) {
            *v = s as f32;
        }
    };
    if w > 256 {
        temp.par_chunks_mut(w)
            .enumerate()
            .for_each(|(y, d)| vertical(y, d));
        temp.par_chunks(w)
            .zip(out.par_chunks_mut(w))
            .for_each(|(s, d)| horizontal(s, d));
    } else {
        for (y, d) in temp.chunks_mut(w).enumerate() {
            vertical(y, d);
        }
        for (s, d) in temp.chunks(w).zip(out.chunks_mut(w)) {
            horizontal(s, d);
        }
    }
    out
}
