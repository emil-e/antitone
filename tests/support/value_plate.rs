//! Signed, nonconstant raster with a disjoint coverage pattern and observable source reads.

use crate::evaluation::{CellRegion, Domain, Error, Grid, RetainedKey, Source};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone)]
pub(crate) struct Plate {
    pub(crate) reads: Arc<AtomicUsize>,
    id: usize,
    pub(crate) domain: Domain,
}
impl Plate {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self {
            reads: Arc::new(AtomicUsize::new(0)),
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            domain: Domain {
                bounds: Some(CellRegion::new([-5, 3], [21, 15])),
                grid: Grid::axis_aligned([2., -1.], [0.5, 2.]),
            },
        }
    }
    pub(crate) fn pixel(&self, p: [i32; 2]) -> [f32; 4] {
        [
            p[0] as f32 * 0.25 - 2.,
            p[1] as f32 * 0.5 + 3.,
            if p == [4, 10] { 20. } else { 0.25 },
            if self.domain.grid.coverage != 0 {
                u8::from(p[1] != 8 && (p[0] + p[1]).rem_euclid(5) != 0) as f32
            } else {
                0.5 + (p[0] + p[1]) as f32 * 1e-5
            },
        ]
    }
}
impl Source for Plate {
    fn domain(&self) -> Domain {
        self.domain
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(("value plate", self.id)))
    }
    fn read(&self, r: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        assert!(self.domain.contains_region(r));
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok((r.y..r.bottom())
            .flat_map(|y| (r.x..r.right()).map(move |x| self.pixel([x, y])))
            .collect())
    }
}
