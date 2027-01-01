use super::*;
use crate::geometry::SourceRaster;
use crate::source_recipe::{SourcePixels, SourceRecipe};

/// Bounded original sample sites shared by statistical and spatial analysis.
/// Native RGB remains uncorrected; positions follow the full active-source grid.
pub struct AnalysisInput {
    grid: SourceRaster,
    rgb: Box<[[f32; 3]]>,
    source_gain: f64,
}

fn bounded_size(size: [u32; 2], maximum: u32) -> [u32; 2] {
    let scale = (f64::from(maximum) / f64::from(size[0].max(size[1]))).min(1.);
    size.map(|n| (f64::from(n) * scale).round().max(1.) as u32)
}

// Nearest centres within the bounded analysis grid. Ties select the later site.
fn centres(extent: usize, count: usize) -> impl Iterator<Item = usize> {
    (0..count).map(move |i| (2 * i + 1) * extent / (2 * count))
}

impl AnalysisInput {
    /// Physical capture fixture for measurements without a project.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn capture(
        source: &LoadedCapture,
        context: &Context,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        let recipe = SourceRecipe::from_capture(source, None);
        Self::from_source(&recipe, source, context, queue, cancelled)
    }

    /// Gather original sites without a roll flat field; fits apply their own correction.
    pub fn from_source(
        source: &SourceRecipe,
        pixels: &impl SourcePixels,
        context: &Context,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        if cancelled() {
            return Ok(None);
        }
        let light = source.original(pixels, None)?;
        Self::gather(source, light, context, queue, cancelled)
    }

    fn gather(
        source: &SourceRecipe,
        light: crate::evaluation::Value,
        context: &Context,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        let area = source.area();
        let size = bounded_size([area.width, area.height], 1024);
        let grid = SourceRaster::new(area, size)?;
        Ok(
            sites::read(context, queue, light, grid, cancelled)?.map(|rgb| Self {
                grid,
                rgb,
                source_gain: source.source_gain(),
            }),
        )
    }

    /// Photo inference dimensions and row-major indices into this grid. Use the
    /// selected sites' original positions for both picture support and correction.
    pub fn photo_sites(&self) -> ([u32; 2], impl Iterator<Item = usize>) {
        let size = bounded_size(self.size(), 384);
        let [columns, rows] = size.map(|n| n as usize);
        let [width, height] = self.size().map(|n| n as usize);
        let indices = centres(height, rows)
            .flat_map(move |y| centres(width, columns).map(move |x| y * width + x));
        (size, indices)
    }

    pub fn source_gain(&self) -> f64 {
        self.source_gain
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
        Ok(DVec3::new(r, g, b))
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
        for y in centres(height, rows) {
            if cancelled() {
                return Ok(None);
            }
            for x in centres(width, columns) {
                let index = y * width + x;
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
