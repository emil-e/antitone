//! Original camera-light measurements shared by spatial detection and roll analysis.
#[cfg(any(test, feature = "test-fixtures"))]
use crate::capture::LoadedCapture;
use crate::{
    Error,
    evaluation::Context,
    geometry::SourceRaster,
    gpu::submission::Queue,
    raw::Rect,
    source_recipe::{SourcePixels, SourceRecipe},
};
use glam::DVec3;

mod gather;

/// Bounded original sample sites shared by statistical and spatial analysis.
/// Native RGB remains uncorrected; positions follow the full active-source grid.
pub struct SourceGrid {
    raster: SourceRaster,
    rgb: Box<[[f32; 3]]>,
    source_gain: f64,
}

pub(crate) fn bounded_size(size: [u32; 2], maximum: u32) -> [u32; 2] {
    let scale = (f64::from(maximum) / f64::from(size[0].max(size[1]))).min(1.);
    size.map(|n| (f64::from(n) * scale).round().max(1.) as u32)
}

impl SourceGrid {
    fn raster(area: Rect) -> Result<SourceRaster, Error> {
        SourceRaster::new(area, bounded_size([area.width, area.height], 1024))
    }

    /// Physical capture fixture for measurements without a project.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn capture(
        source: &LoadedCapture,
        context: &Context,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>, Error> {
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
    ) -> Result<Option<Self>, Error> {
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
    ) -> Result<Option<Self>, Error> {
        let raster = Self::raster(source.area())?;
        Ok(
            gather::read(context, queue, light, raster, cancelled)?.map(|rgb| Self {
                raster,
                rgb,
                source_gain: source.source_gain(),
            }),
        )
    }

    pub fn source_gain(&self) -> f64 {
        self.source_gain
    }

    pub fn area(&self) -> Rect {
        self.raster.region()
    }

    pub fn size(&self) -> [u32; 2] {
        self.raster.size()
    }

    pub fn position(&self, index: usize) -> Result<[u32; 2], Error> {
        let [w, h] = self.size();
        if index >= w as usize * h as usize {
            return Err(Error::InvalidParameter(
                "position is outside captured source grid",
            ));
        }
        self.raster
            .source_pixel([index as u32 % w, index as u32 / w])
    }

    pub fn pixel(&self, index: usize) -> Result<[f32; 3], Error> {
        self.rgb.get(index).copied().ok_or(Error::InvalidParameter(
            "sample is outside captured source grid",
        ))
    }

    /// Original source light in units of nominal white, before correction.
    pub fn source_light(&self, index: usize) -> Result<DVec3, Error> {
        Ok(DVec3::from_array(self.pixel(index)?.map(f64::from)))
    }

    /// Explicit owned payload; excludes Arc/allocator bookkeeping and process/driver memory.
    pub fn retained_bytes(&self) -> u64 {
        (size_of::<Self>() + std::mem::size_of_val(&*self.rgb)) as u64
    }
}

#[cfg(test)]
mod tests;
