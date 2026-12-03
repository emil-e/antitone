//! Bounded preview evidence for sampling film without tracing its perimeter.
use crate::Error;
use crate::geometry::SourceRegion;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// How a measured film footprint can contribute to analysis populations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cell {
    Clear,
    Attenuated,
    Excluded,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FilmSupport {
    size: [u32; 2],
    cells: Arc<str>,
}

impl FilmSupport {
    pub(super) fn new(size: [u32; 2], cells: impl Iterator<Item = Cell>) -> Self {
        Self {
            size,
            cells: cells
                .map(|cell| match cell {
                    Cell::Clear => 'C',
                    Cell::Attenuated => 'A',
                    Cell::Excluded => 'X',
                })
                .collect::<String>()
                .into(),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), Error> {
        if self.size.iter().any(|&n| !(16..=768).contains(&n))
            || self.cells.len() != (self.size[0] * self.size[1]) as usize
            || !self.cells.bytes().all(|c| matches!(c, b'C' | b'A' | b'X'))
        {
            return Err(Error::InvalidParameter("invalid film sampling mask"));
        }
        Ok(())
    }

    /// Qualify the full footprint and its safety band. The outer raster censors
    /// the mask; it is not evidence of a film edge. Clear and attenuated cells
    /// can both support picture samples, but only clear cells can extend the
    /// film sample population outside the reviewed picture.
    pub(crate) fn classify(
        &self,
        footprint: SourceRegion,
        active: SourceRegion,
        inset: f64,
    ) -> Cell {
        if !inset.is_finite()
            || inset < 0.
            || active.validate().is_err()
            || self.size.iter().any(|&axis| !(16..=768).contains(&axis))
            || self.cells.len() != (self.size[0] * self.size[1]) as usize
            || !active.contains_region(footprint)
        {
            return Cell::Excluded;
        }
        let start = [footprint.x - active.x, footprint.y - active.y];
        let extent = [footprint.width, footprint.height];
        let raster = [active.width, active.height];
        let [[left, right], [top, bottom]] = std::array::from_fn(|axis| {
            let scale = f64::from(self.size[axis]) / f64::from(raster[axis]);
            let first = (f64::from(start[axis]) + 0.5 - inset).max(0.);
            let last = f64::from(start[axis] + extent[axis]) - 0.5 + inset;
            [
                (first * scale) as usize,
                ((last * scale) as usize).min(self.size[axis] as usize - 1),
            ]
        });
        let mut clear = true;
        for y in top..=bottom {
            let row = y * self.size[0] as usize;
            for &cell in &self.cells.as_bytes()[row + left..=row + right] {
                match cell {
                    b'C' => {}
                    b'A' => clear = false,
                    _ => return Cell::Excluded,
                }
            }
        }
        if clear { Cell::Clear } else { Cell::Attenuated }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_band_excludes_perforations_and_cuts_without_inventing_a_camera_edge() {
        // One preview cell spans ten source pixels. The hole is a single interior
        // cell; the straight cut is represented by cells, not a fitted line.
        let size = [32, 24];
        let cells = (0..size[1]).flat_map(|y| {
            (0..size[0]).map(move |x| match (x, y) {
                (28.., _) | (6, 8) => Cell::Excluded,
                (12..24, 5..20) => Cell::Attenuated,
                _ => Cell::Clear,
            })
        });
        let mask = FilmSupport::new(size, cells);
        mask.validate().unwrap();
        let active = [10, 12, 320, 240].into();
        let classify = |x, y, inset| mask.classify([x, y, 4, 4].into(), active, inset);
        assert_eq!(classify(10, 12, 4.), Cell::Clear); // camera corner
        assert_eq!(classify(68, 93, 0.), Cell::Excluded); // footprint overlaps hole
        assert_eq!(classify(65, 93, 0.), Cell::Clear); // near but outside hole
        assert_eq!(classify(65, 93, 4.), Cell::Excluded); // eroded margin
        assert_eq!(classify(284, 120, 4.), Cell::Excluded); // margin reaches cut
        assert_eq!(classify(284, 120, 0.), Cell::Clear);
        assert_eq!(classify(170, 120, 4.), Cell::Attenuated); // picture density is allowed
        assert_eq!(classify(120, 120, 4.), Cell::Clear); // undisturbed clear rebate
        assert_eq!(classify(120, 120, -20.), Cell::Excluded);
        assert_eq!(classify(120, 120, f64::NAN), Cell::Excluded);
    }
}
