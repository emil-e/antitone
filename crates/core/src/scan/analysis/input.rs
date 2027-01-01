use super::*;
use crate::geometry::SourceRaster;
use crate::source_recipe::SourceRecipe;

/// Bounded original sample sites shared by statistical and spatial analysis.
/// Native RGB remains uncorrected; positions follow the full active-source grid.
pub struct AnalysisInput {
    grid: SourceRaster,
    rgb: Box<[[f32; 3]]>,
    source_gain: f64,
}

pub(crate) const ANALYSIS_LONG_EDGE: u32 = 1024;
const PHOTO_ANALYSIS_LONG_EDGE: u32 = 384;

impl AnalysisInput {
    /// Physical capture fixture for single-grid measurements without a project.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn capture(
        source: &LoadedCapture,
        context: &Context,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        if cancelled() {
            return Ok(None);
        }
        let recipe = SourceRecipe::from_capture(source, None);
        Self::capture_at(
            recipe.original(source, None)?,
            recipe.area(),
            recipe.source_gain(),
            context,
            queue,
            ANALYSIS_LONG_EDGE,
            cancelled,
        )
    }

    /// Independently select original sites for statistics and photo inference.
    /// Use a source without a roll flat field; fits apply their own correction to the sites.
    pub fn capture_with_photo_grid(
        source: &SourceRecipe,
        light: crate::evaluation::Value,
        context: &Context,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<(Arc<Self>, Arc<Self>)>> {
        if cancelled() {
            return Ok(None);
        }
        source.require_original(&light, None)?;
        let capture = |maximum| {
            Self::capture_at(
                light.clone(),
                source.area(),
                source.source_gain(),
                context,
                queue,
                maximum,
                &cancelled,
            )
        };
        let Some(grid) = capture(ANALYSIS_LONG_EDGE)? else {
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
            let Some(photo_grid) = capture(PHOTO_ANALYSIS_LONG_EDGE)? else {
                return Ok(None);
            };
            Arc::new(photo_grid)
        };
        Ok(Some((grid, photo_grid)))
    }

    fn capture_at(
        light: crate::evaluation::Value,
        area: Rect,
        source_gain: f64,
        context: &Context,
        queue: &Queue,
        maximum: u32,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        let scale = (f64::from(maximum) / f64::from(area.width.max(area.height))).min(1.);
        let size = [area.width, area.height].map(|n| (f64::from(n) * scale).round().max(1.) as u32);
        let grid = SourceRaster::new(area, size)?;
        Ok(
            sites::read(context, queue, light, grid, cancelled)?.map(|rgb| Self {
                grid,
                rgb,
                source_gain,
            }),
        )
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
