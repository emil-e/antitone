//! GPU sampling and photographic response for roll analysis.

use super::{ForwardModel, FrameSamples, Proposal};
use crate::{Error, evaluation, processing::NegativeInput};
use glam::DVec3;
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

mod sampling;
pub use sampling::CameraSampler;

#[cfg(test)]
mod tests;

pub struct ResponseModel<'a> {
    context: &'a evaluation::Context,
    queue: &'a crate::gpu::submission::Queue,
}

impl<'a> ResponseModel<'a> {
    pub fn new(context: &'a evaluation::Context, gpu: &'a crate::gpu::submission::Queue) -> Self {
        Self {
            context,
            queue: gpu,
        }
    }

    /// Form a zero-exposure proposal and a separate EV for the classifier preview.
    pub fn grade_anchors(
        &mut self,
        frames: &[FrameSamples<'_>],
        negative: NegativeInput,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<(Proposal, f64)>, Error> {
        super::grade_anchors(frames, negative, self, cancelled)
    }

    pub fn semantic_refit(
        &mut self,
        proposal: &mut Proposal,
        frames: &[FrameSamples<'_>],
        cancelled: &mut impl FnMut() -> bool,
        classify: impl FnMut(
            usize,
            &[usize],
            &mut dyn FnMut() -> bool,
        ) -> Result<Option<Vec<bool>>, Error>,
    ) -> Result<bool, Error> {
        super::semantic_refit(proposal, frames, self, cancelled, classify)
    }
}

struct CameraSamples {
    domain: evaluation::Domain,
    points: Arc<[DVec3]>,
}

impl evaluation::Source for CameraSamples {
    fn domain(&self) -> evaluation::Domain {
        self.domain
    }

    fn read(
        &self,
        region: evaluation::CellRegion,
    ) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let region = crate::geometry::source_region(region)?;
        let mut pixels = Vec::with_capacity((region.width * region.height) as usize);
        for y in region.y..region.y + region.height {
            for x in region.x..region.x + region.width {
                let index =
                    (u64::from(y) * u64::from(self.domain.finite()?.width) + u64::from(x)) as usize;
                let point = self.points.get(index).copied().unwrap_or_default();
                let rgb = point.as_vec3();
                // These vectors already include residual correction; the developed-source
                // ceiling no longer describes them. Require their actual f32 representation.
                if !rgb.is_finite() || point.min_element() < 0. {
                    return Err(Error::InvalidParameter(
                        "analysis corrected camera samples exceed the f32 domain",
                    )
                    .into());
                }
                pixels.push([rgb.x, rgb.y, rgb.z, 0.]);
            }
        }
        Ok(pixels)
    }
}

impl ForwardModel for ResponseModel<'_> {
    fn read(
        &mut self,
        negative: NegativeInput,
        points: &[DVec3],
        cancelled: &mut dyn FnMut() -> bool,
        consume: &mut dyn FnMut(usize, DVec3) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        if cancelled() {
            return Ok(false);
        }
        if points.is_empty() {
            return Ok(true);
        }
        let width = points.len().min(4096) as u32;
        let height = u32::try_from(points.len().div_ceil(width as usize))
            .map_err(|_| Error::InvalidParameter("analysis response batch is too large"))?;
        // This is an index grid over captured camera vectors, not a reconstructed photograph.
        // Only pointwise interpretation runs here; physical source support was selected earlier.
        let domain = evaluation::Domain {
            bounds: Some(crate::evaluation::CellRegion::new([0, 0], [width, height])),
            grid: evaluation::Grid::axis_aligned([0.; 2], [1.; 2]),
        };
        let camera = evaluation::source(Arc::new(CameraSamples {
            domain,
            points: points.to_vec().into(),
        }));
        let readout = crate::photographic::graph::camera_response::normalized(camera, negative)?;
        let request = self.context.request(
            readout.clone(),
            evaluation::Region {
                bounds: domain.finite()?,
                grid: domain.grid,
            },
            evaluation::Tiling { tile: [width, 16] },
        )?;
        let cancelled = RefCell::new(cancelled);
        let interrupted = Cell::new(false);

        let result = self.context.read(
            self.queue,
            &request,
            || {
                let mut predicate = cancelled.borrow_mut();
                interrupted.get() || (**predicate)()
            },
            |block, pixels| {
                let block = crate::geometry::source_region(block)?;
                for (index, pixel) in pixels.iter().enumerate() {
                    let mut predicate = cancelled.borrow_mut();
                    if (**predicate)() {
                        interrupted.set(true);
                        return Ok(());
                    }
                    drop(predicate);
                    let x = block.x + index as u32 % block.width;
                    let y = block.y + index as u32 / block.width;
                    let index = (u64::from(y) * u64::from(width) + u64::from(x)) as usize;
                    if index >= points.len() {
                        continue;
                    }
                    if !pixel.iter().all(|value| value.is_finite()) || pixel[3] < 0. {
                        return Err(Error::NumericalOverflow.into());
                    }
                    let positive = DVec3::new(
                        f64::from(pixel[0]),
                        f64::from(pixel[1]),
                        f64::from(pixel[2]),
                    );
                    consume(index, positive)?;
                }
                Ok(())
            },
        )?;

        Ok(result.is_some())
    }
}
