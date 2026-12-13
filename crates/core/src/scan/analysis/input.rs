use super::*;
use crate::geometry::SourceRaster;

/// Bounded original sample sites shared by statistical and spatial analysis.
/// Native RGB remains uncorrected; positions follow the full active-source grid.
pub struct AnalysisInput {
    grid: SourceRaster,
    rgb: Box<[[f32; 3]]>,
}

pub(crate) const ANALYSIS_LONG_EDGE: u32 = 1024;

/// A regular, integer-strided view into the captured source grid; no resampled pixels.
#[derive(Clone, Copy)]
pub struct AnalysisWindow {
    origin: [u32; 2],
    stride: u32,
    size: [u32; 2],
    source_width: u32,
}

impl AnalysisWindow {
    pub(crate) fn size(self) -> [usize; 2] {
        self.size.map(|v| v as usize)
    }

    pub(crate) fn index(self, local: usize) -> usize {
        let x = self.origin[0] + local as u32 % self.size[0] * self.stride;
        let y = self.origin[1] + local as u32 / self.size[0] * self.stride;
        (y * self.source_width + x) as usize
    }
}

impl AnalysisInput {
    /// Copy bounded original sites from an already acquired native raster.
    pub fn capture(
        source: &DevelopedSource,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        let area = source.area();
        let (width, height) = source.preview_dimensions(ANALYSIS_LONG_EDGE)?;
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

    pub(crate) fn select(
        &self,
        area: Rect,
        budget: usize,
        mut inside: impl FnMut(Rect) -> bool,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<usize>>> {
        if !self.area().contains_region(area) || budget == 0 {
            return Err(Error::InvalidParameter("invalid camera sampling request"));
        }
        // Statistical populations mask one source-wide grid rather than rephasing
        // its strata whenever the reviewed region moves.
        let window = self.window(self.area(), u32::MAX)?;
        let [width, height] = window.size();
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
                let index = window.index(sy * width + sx);
                let [x, y] = self.position(index)?;
                let cell = Rect {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                if area.contains_region(cell) && inside(cell) {
                    selected.push(index);
                }
            }
        }
        Ok((!cancelled()).then_some(selected))
    }

    pub(crate) fn window(&self, area: Rect, limit: u32) -> Result<AnalysisWindow> {
        if !self.area().contains_region(area) || limit == 0 {
            return Err(Error::InvalidParameter("invalid spatial sampling window"));
        }
        let size = self.size();
        let bounds: [[u32; 2]; 2] = std::array::from_fn(|axis| {
            let low = [area.x, area.y][axis];
            let high = low + [area.width, area.height][axis];
            let at = |i| {
                self.grid
                    .source_pixel(if axis == 0 { [i, 0] } else { [0, i] })
                    .expect("captured grid position")[axis]
            };
            [
                (0..size[axis])
                    .find(|&i| at(i) >= low)
                    .unwrap_or(size[axis]),
                (0..size[axis])
                    .find(|&i| at(i) >= high)
                    .unwrap_or(size[axis]),
            ]
        });
        let extent = bounds.map(|[low, high]| high - low);
        if extent.contains(&0) {
            return Err(Error::UnusableSample(
                "picture contains no captured sample sites",
            ));
        }
        let stride = extent[0].max(extent[1]).div_ceil(limit);
        Ok(AnalysisWindow {
            origin: bounds.map(|v| v[0]),
            stride,
            size: extent.map(|v| v.div_ceil(stride)),
            source_width: size[0],
        })
    }
}

#[cfg(test)]
mod tests;
