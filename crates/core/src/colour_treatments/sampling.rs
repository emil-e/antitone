//! Shared final-cube sampling; providers own the material response and provenance.
#[cfg(test)]
use super::authoring;
use super::{Coordinates, Lut3D, failure, require, smooth};
use crate::Error;
use glam::DVec3;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn bake(
    size: u32,
    cancel: &AtomicBool,
    sample: &(impl Fn(DVec3) -> Result<DVec3, Error> + Sync),
) -> Result<Arc<Lut3D>, Error> {
    bake_nodes(size, cancel, &|i| sample(smooth::scene(position(size, i))?))
}

pub(super) fn position(size: u32, i: usize) -> DVec3 {
    let n = size as usize;
    DVec3::new((i % n) as f64, (i / n % n) as f64, (i / (n * n)) as f64) / f64::from(size - 1)
}

/// Red varies fastest, then green, then blue. An aligned provider can supply
/// a sample by index without inverting the smooth scene coordinates.
pub(super) fn bake_nodes(
    size: u32,
    cancel: &AtomicBool,
    sample: &(impl Fn(usize) -> Result<DVec3, Error> + Sync),
) -> Result<Arc<Lut3D>, Error> {
    require(
        (2..=super::MAX_GRID_SIZE).contains(&size),
        "unsupported material LUT grid",
    )?;
    let n = size as usize;
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
        .min(n);
    let chunks = std::thread::scope(|scope| {
        let handles = (0..workers)
            .map(|worker| {
                scope.spawn(move || {
                    let start = worker * n / workers;
                    let end = (worker + 1) * n / workers;
                    let mut values = Vec::with_capacity((end - start) * n * n);
                    for row in start * n..end * n {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(failure("look preparation cancelled"));
                        }
                        for i in row * n..(row + 1) * n {
                            values.push(sample(i)?.to_array().map(|v| v as f32));
                        }
                    }
                    Ok(values)
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .map_err(|_| failure("material bake worker panicked"))?
            })
            .collect::<Result<Vec<_>, Error>>()
    })?;
    Ok(Arc::new(Lut3D::with_coordinates(
        size,
        Coordinates::SmoothRgb,
        chunks.into_iter().flatten().collect(),
    )?))
}

#[cfg(test)]
pub(super) fn assert_material_vertices(
    lut: &Lut3D,
    response: impl Fn(DVec3) -> Result<DVec3, Error>,
) {
    // Check the bake's connection to its native model separately from off-grid
    // approximation. Corners and asymmetric interior vertices expose wrong
    // channel/axis order, domain or response without a perceptual tolerance.
    let n = lut.size();
    assert_eq!(
        lut.domain(),
        (
            [authoring::DOMAIN_MIN as f32; 3],
            [authoring::domain_max() as f32; 3]
        )
    );
    let last = f64::from(n - 1);
    for b in [0, n / 3, n - 1] {
        for g in [0, n / 2, n - 1] {
            for r in [0, n / 4, n - 1] {
                let index = DVec3::from_array([r, g, b].map(f64::from));
                let input = smooth::scene(index / last).unwrap();
                let expected = response(input).unwrap().to_array().map(|v| v as f32);
                assert_eq!(lut.nodes()[((b * n + g) * n + r) as usize], expected);
            }
        }
    }
}
