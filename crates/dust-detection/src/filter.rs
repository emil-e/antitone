use rayon::prelude::*;

pub(super) fn reflect(i: isize, n: usize) -> usize {
    let k = i.rem_euclid(2 * n as isize) as usize;
    if k < n { k } else { 2 * n - 1 - k }
}

const BAND_ROWS: usize = 48;
const STRIP_WIDTH: usize = 512;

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

    let rows: Vec<_> = (0..h + 2 * r)
        .map(|y| {
            let start = reflect(y as isize - r as isize, h) * w;
            &data[start..start + w]
        })
        .collect();
    let mut out = vec![0.; data.len()];
    out.par_chunks_mut(w * BAND_ROWS)
        .enumerate()
        .for_each(|(band, output)| {
            // Adjacent rows reuse almost the entire vertical window. Traverse a narrow
            // strip at a time so even the 161-tap filter can reuse those samples in cache.
            for x in (0..w).step_by(STRIP_WIDTH) {
                let end = (x + STRIP_WIDTH).min(w);
                for (i, row) in output.chunks_exact_mut(w).enumerate() {
                    let y = band * BAND_ROWS + i;
                    let window = &rows[y..y + weights.len()];
                    convolve(
                        &mut row[x..end],
                        &weights,
                        window.iter().map(|s| &s[x..end]),
                    );
                }
            }

            // Copy one complete vertical result before overwriting it horizontally.
            let mut padded = vec![0.; w + 2 * r];
            for row in output.chunks_exact_mut(w) {
                padded[r..r + w].copy_from_slice(row);
                for i in 0..r {
                    padded[i] = row[reflect(i as isize - r as isize, w)];
                    padded[r + w + i] = row[reflect((w + i) as isize, w)];
                }
                for (i, strip) in row.chunks_mut(STRIP_WIDTH).enumerate() {
                    let x = i * STRIP_WIDTH;
                    convolve(strip, &weights, padded[x..].windows(strip.len()));
                }
            }
        });
    out
}

fn convolve<'a>(output: &mut [f32], weights: &[f64], samples: impl Iterator<Item = &'a [f32]>) {
    let mut accum = [0.; STRIP_WIDTH];
    for (&weight, input) in weights.iter().zip(samples) {
        for (sum, &sample) in accum.iter_mut().zip(input) {
            *sum += f64::from(sample) * weight;
        }
    }
    for (pixel, &sum) in output.iter_mut().zip(&accum) {
        *pixel = sum as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impulse_crosses_strip_and_band_boundaries_and_reflects_at_frame_edges() {
        let (w, h) = (STRIP_WIDTH + 17, BAND_ROWS + 13);
        let mut data = vec![0.; w * h];
        data[(BAND_ROWS - 1) * w + STRIP_WIDTH] = 1.;
        data[w * h - 1] = 1.;
        data[0] = 1.;
        let filtered = gaussian(&data, w, 1., 1);

        let side = (-0.5_f64).exp();
        let scale = 1. / (1. + 2. * side);
        let neighbour = side * scale;
        let corner = (scale + neighbour) as f32;
        assert_eq!(
            filtered[0],
            (f64::from(corner) * (scale + neighbour)) as f32
        );
        assert_eq!(filtered[w * h - 1], filtered[0]);
        assert_eq!(
            filtered[BAND_ROWS * w + STRIP_WIDTH - 1],
            (f64::from(neighbour as f32) * neighbour) as f32
        );
        assert_eq!(filtered[BAND_ROWS * w + STRIP_WIDTH + 2], 0.);
    }
}
