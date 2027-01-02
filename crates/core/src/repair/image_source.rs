//! Original, unrepaired neutral image queries for donor search.

use crate::{
    Error,
    geometry::SourceRegion,
    repair::{Ap1, BaseImage},
    source_recipe::SourcePixels,
};
use std::sync::Arc;
use {crate::evaluation, crate::photographic::stages::flat_field::GpuFlatField};

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod tests;

mod neighbourhood;
pub struct Source<'a> {
    context: &'a evaluation::Context,
    queue: &'a crate::gpu::submission::Queue,
    image: evaluation::Value,
}

impl<'a> Source<'a> {
    pub fn from_recipe(
        field: Option<Arc<GpuFlatField>>,
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        capture: &impl SourcePixels,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<Self, Error> {
        let light = recipe.neutral.source.original(capture, field.clone())?;
        let unrepaired =
            crate::photographic::graph::composition::original_positive(light, field, recipe)?;
        Self::from_image(context, gpu, unrepaired)
    }

    pub(crate) fn from_image(
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        image: evaluation::Value,
    ) -> Result<Self, Error> {
        Ok(Self {
            context,
            queue: gpu,
            image,
        })
    }

    pub fn find_donor(
        &mut self,
        mask: &super::RepairMask,
        preferred: Option<[i32; 2]>,
        active: SourceRegion,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<super::SearchOutcome, Error> {
        super::search_image(
            mask,
            preferred,
            active,
            &mut neighbourhood::Neighbourhood::new(self, mask, active),
            std::time::Instant::now() + super::SEARCH_BUDGET,
            super::SEARCH_ACCEPTABLE_SCORE,
            &mut super::Execution { cancelled },
        )
    }

    pub fn repair_succeeded(
        &self,
        repair: &crate::repair::Repair,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<bool>, Error> {
        let healed =
            crate::photographic::stages::healing::operation::healing_image(&self.image, repair)?;
        let point = repair
            .mask
            .selected_points()
            .next()
            .expect("validated repair mask is nonempty");
        let region = evaluation::CellRegion::new(point.map(|v| v as i32), [1, 1]);
        let demand = evaluation::Demand::region(healed, region)?;
        let mut succeeded = false;
        let result = self
            .context
            .read(self.queue, &demand, cancelled, |_, pixels| {
                succeeded = pixels[0][3] >= 0.;
                Ok(())
            })?;
        Ok(result.map(|_| succeeded))
    }

    #[cfg(test)]
    pub(crate) fn image(&self) -> &evaluation::Value {
        &self.image
    }
}

impl BaseImage for Source<'_> {
    fn read(
        &mut self,
        region: SourceRegion,
        needed: Option<&[bool]>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Ap1>>, Error> {
        self.read_pixels(region, cancelled)?
            .map(|p| select(p, needed))
            .transpose()
    }
}
/// Only selected cells are numerical inputs. Unused cells may contain nonfinite values.
fn select(mut pixels: Vec<Ap1>, needed: Option<&[bool]>) -> Result<Vec<Ap1>, Error> {
    if needed.is_some_and(|mask| mask.len() != pixels.len()) {
        return Err(Error::InvalidParameter(
            "repair input selection differs from its region",
        ));
    }
    for (i, p) in pixels.iter_mut().enumerate() {
        if needed.is_some_and(|mask| !mask[i]) {
            *p = [0.; 3];
        } else if !p.iter().all(|v| v.is_finite()) {
            return Err(Error::NumericalOverflow);
        }
    }
    Ok(pixels)
}

impl Source<'_> {
    fn read_pixels(
        &mut self,
        region: SourceRegion,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Ap1>>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let bounds = crate::geometry::cell_region(region)?;
        let cells = usize::try_from(u64::from(region.width) * u64::from(region.height))
            .map_err(|_| Error::InvalidParameter("repair input region is too large"))?;
        let demand = evaluation::Demand::region(self.image.clone(), bounds)?;
        let mut pixels = vec![[0.; 3]; cells];

        let result = self
            .context
            .read(self.queue, &demand, cancelled, |block, values| {
                for (row, samples) in values.chunks_exact(block.width as usize).enumerate() {
                    let start = bounds.index([block.x, block.y + row as i32]);
                    for (dst, &[r, g, b, _]) in pixels[start..].iter_mut().zip(samples) {
                        *dst = [r, g, b];
                    }
                }
                Ok(())
            })?;

        Ok(result.map(|_| pixels))
    }
}
