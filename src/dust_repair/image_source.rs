//! Original, unrepaired neutral image queries for Dust donor search.

use crate::{
    Error,
    dust_repair::{Ap1, BaseImage},
    geometry::SourceRegion,
    scan::DevelopedSource,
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
    budget: evaluation::Tiling,
}

impl<'a> Source<'a> {
    pub fn from_recipe(
        field: Option<Arc<GpuFlatField>>,
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        developed: &Arc<DevelopedSource>,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<Self, Error> {
        recipe.neutral.require_source(developed)?;
        let unrepaired = crate::photographic::graph::composition::original_unrepaired(
            crate::acquisition::camera::camera_source(developed)?,
            field,
            recipe,
        )?;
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
            budget: evaluation::Tiling { tile: [512, 128] },
        })
    }

    pub fn find_donor(
        &mut self,
        support: &super::SupportMask,
        preferred: Option<[i32; 2]>,
        active: SourceRegion,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<super::SearchOutcome, Error> {
        super::search_image(
            support,
            preferred,
            active,
            &mut neighbourhood::Neighbourhood::new(self, support, active),
            std::time::Instant::now() + super::SEARCH_BUDGET,
            super::SEARCH_ACCEPTABLE_SCORE,
            &mut super::Execution { cancelled },
        )
    }

    pub fn repair_succeeded(
        &self,
        repair: &crate::dust_repair::Repair,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<bool>, Error> {
        let healed =
            crate::photographic::stages::healing::operation::healing_image(&self.image, repair)?;
        let point = repair
            .support
            .selected_points()
            .next()
            .expect("validated repair support is nonempty");
        let region = evaluation::CellRegion::new(point.map(|v| v as i32), [1, 1]);
        let query = self.context.request(
            healed.clone(),
            evaluation::Region {
                bounds: region,
                grid: healed.domain().grid,
            },
            self.budget,
        )?;
        let mut succeeded = false;
        let result = self
            .context
            .read(self.queue, &query, cancelled, |_, pixels| {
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
        region.validate()?;
        let cells = usize::try_from(u64::from(region.width) * u64::from(region.height))
            .map_err(|_| Error::InvalidParameter("repair input region is too large"))?;
        let evaluation = self.context.request(
            self.image.clone(),
            evaluation::Region {
                bounds: region.try_into()?,
                grid: self.image.domain().grid,
            },
            self.budget,
        )?;
        let mut pixels = vec![[0.; 3]; cells];

        let result = self
            .context
            .read(self.queue, &evaluation, cancelled, |block, values| {
                let block = crate::geometry::SourceRegion::try_from(block)?;
                for (index, pixel) in values.iter().enumerate() {
                    let x = block.x + index as u32 % block.width - region.x;
                    let y = block.y + index as u32 / block.width - region.y;
                    let destination =
                        (u64::from(y) * u64::from(region.width) + u64::from(x)) as usize;
                    pixels[destination] = [pixel[0], pixel[1], pixel[2]];
                }
                Ok(())
            })?;

        Ok(result.map(|_| pixels))
    }
}
