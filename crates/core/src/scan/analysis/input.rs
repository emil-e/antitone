use super::*;
use crate::geometry::SourceRaster;

/// Bounded original sample sites shared by statistical and spatial analysis.
/// Native RGB remains uncorrected; positions follow the full active-source grid.
pub struct AnalysisInput {
    grid: SourceRaster,
    rgb: Box<[[f32; 3]]>,
}

pub(crate) const ANALYSIS_LONG_EDGE: u32 = 1024;
const PHOTO_ANALYSIS_LONG_EDGE: u32 = 384;

impl AnalysisInput {
    /// Copy bounded original sites from an already acquired native raster.
    pub fn capture(
        source: &DevelopedSource,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        Self::capture_at(source, ANALYSIS_LONG_EDGE, cancelled)
    }

    /// Capture the region-analysis and photo-analysis grids from the same development.
    /// Each grid selects its own original camera sites; neither is derived from the other.
    pub fn capture_with_photo_grid(
        source: &DevelopedSource,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<(Arc<Self>, Arc<Self>)>> {
        let Some(grid) = Self::capture(source, &mut cancelled)? else {
            return Ok(None);
        };
        let grid = Arc::new(grid);
        let photo_grid = if grid
            .size()
            .into_iter()
            .all(|edge| edge <= PHOTO_ANALYSIS_LONG_EDGE)
        {
            grid.clone()
        } else {
            let Some(photo_grid) = Self::capture_at(source, PHOTO_ANALYSIS_LONG_EDGE, cancelled)?
            else {
                return Ok(None);
            };
            Arc::new(photo_grid)
        };
        Ok(Some((grid, photo_grid)))
    }

    fn capture_at(
        source: &DevelopedSource,
        maximum: u32,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        let area = source.area();
        let (width, height) = source.preview_dimensions(maximum)?;
        let size = [width, height];
        let grid = SourceRaster::new(area, size)?;
        let image = source.camera_image()?;
        let mut rgb = Vec::with_capacity((size[0] * size[1]) as usize);
        for y in 0..size[1] {
            if cancelled() {
                return Ok(None);
            }
            for x in 0..size[0] {
                let [sx, sy] = grid.source_pixel([x, y])?;
                let p = image.pixel_samples(sx, sy)?;
                rgb.push([p[0], p[1], p[2]]);
            }
        }
        Ok((!cancelled()).then(|| Self {
            grid,
            rgb: rgb.into_boxed_slice(),
        }))
    }

    pub fn area(&self) -> Rect {
        self.grid.region()
    }

    pub fn size(&self) -> [u32; 2] {
        self.grid.size()
    }

    pub fn position(&self, index: usize) -> Result<[u32; 2]> {
        let [w, h] = self.size();
        if index >= w as usize * h as usize {
            return Err(Error::InvalidParameter(
                "position is outside captured source grid",
            ));
        }
        self.grid.source_pixel([index as u32 % w, index as u32 / w])
    }

    pub fn pixel(&self, index: usize) -> Result<[f32; 4]> {
        let p = self.rgb.get(index).ok_or(Error::InvalidParameter(
            "sample is outside captured source grid",
        ))?;
        Ok([p[0], p[1], p[2], 0.])
    }

    /// Original source light in units of nominal white, before correction.
    pub fn source_light(&self, index: usize) -> Result<DVec3> {
        let [r, g, b, _] = self.pixel(index)?.map(f64::from);
        Ok(DVec3::new(r, g, b) / 65535.)
    }

    /// Explicit owned payload; excludes Arc/allocator bookkeeping and process/driver memory.
    pub fn retained_bytes(&self) -> u64 {
        (size_of::<Self>() + std::mem::size_of_val(&*self.rgb)) as u64
    }

    fn sample_cell(&self, index: usize) -> Result<Rect> {
        let [x, y] = self.position(index)?;
        Ok(Rect {
            x,
            y,
            width: 1,
            height: 1,
        })
    }

    /// Stratify the eligible population rather than the source. A narrow
    /// strip between ordinary sample rows should still get its full vote.
    pub fn select_eligible(
        &self,
        area: Rect,
        budget: usize,
        mut inside: impl FnMut(Rect) -> bool,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<usize>>> {
        if !self.area().contains_region(area) || budget == 0 {
            return Err(Error::InvalidParameter("invalid camera sampling request"));
        }
        let [width, height] = self.size().map(|edge| edge as usize);
        // Keep one bit per captured site, not a grid-sized vector of indices.
        let mut mask = vec![0u64; (width * height).div_ceil(64)];
        for y in 0..height {
            if cancelled() {
                return Ok(None);
            }
            for index in y * width..(y + 1) * width {
                let cell = self.sample_cell(index)?;
                if area.contains_region(cell) && inside(cell) {
                    mask[index / 64] |= 1 << (index % 64);
                }
            }
        }
        Ok((!cancelled()).then(|| stratified_sites(mask, budget)))
    }

    /// Select indices on a fixed grid across the whole source, then filter by area and eligibility.
    pub fn select(
        &self,
        area: Rect,
        budget: usize,
        mut inside: impl FnMut(Rect) -> bool,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<usize>>> {
        if !self.area().contains_region(area) || budget == 0 {
            return Err(Error::InvalidParameter("invalid camera sampling request"));
        }
        let [width, height] = self.size().map(|edge| edge as usize);
        let columns = ((budget as f64 * width as f64 / height as f64).sqrt() as usize)
            .max(1)
            .min(budget)
            .min(width);
        let rows = (budget / columns).min(height);
        let mut selected = Vec::with_capacity(columns * rows);
        for y in 0..rows {
            if cancelled() {
                return Ok(None);
            }
            let sy = (2 * y + 1) * height / (2 * rows);
            for x in 0..columns {
                let sx = (2 * x + 1) * width / (2 * columns);
                let index = sy * width + sx;
                let cell = self.sample_cell(index)?;
                if area.contains_region(cell) && inside(cell) {
                    selected.push(index);
                }
            }
        }
        Ok((!cancelled()).then_some(selected))
    }
}

fn stratified_sites(mask: Vec<u64>, budget: usize) -> Vec<usize> {
    let population: usize = mask.iter().map(|word| word.count_ones() as usize).sum();
    let count = budget.min(population);
    // One rank in each disjoint bin. Vary its phase by the golden ratio so
    // periodic detail (e.g. alternating columns) cannot lock to a fixed stride.
    let mut ranks = (0..count).map(|i| {
        let start = i * population / count;
        let end = (i + 1) * population / count;
        let phase = (i as u32 + 1).wrapping_mul(0x9e37_79b9);
        start + ((u64::from(phase) * (end - start) as u64) >> 32) as usize
    });

    let mut selected = Vec::with_capacity(count);
    let mut rank = 0;
    let mut next = ranks.next();
    for (index, mut word) in mask.into_iter().enumerate() {
        while word != 0 {
            if next == Some(rank) {
                selected.push(index * 64 + word.trailing_zeros() as usize);
                next = ranks.next();
            }
            word &= word - 1;
            rank += 1;
        }
    }
    selected
}

#[cfg(test)]
mod tests;
