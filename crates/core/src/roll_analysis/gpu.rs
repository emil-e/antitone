//! GPU sampling and photographic response for roll analysis.

use super::{FrameSamples, MAX_SAMPLES_PER_FRAME};
use crate::{Error, evaluation, processing::NegativeInput};
use glam::DVec3;
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

#[cfg(feature = "photo-inference")]
pub mod film_photo;
pub mod fit;
mod sampling;
pub use sampling::CameraSampler;

#[cfg(test)]
mod tests;

// Camera samples and their pointwise responses share an index grid, not a
// reconstructed image. Physical support is selected before gathering the sites.
const BUDGET: evaluation::Tiling = evaluation::Tiling { tile: [1, 8192] };

fn site_domain(count: usize) -> Result<evaluation::Domain, Error> {
    let count = u32::try_from(count)
        .ok()
        .filter(|v| *v > 0)
        .ok_or(Error::InvalidParameter("invalid camera sample batch"))?;
    Ok(evaluation::Domain {
        bounds: Some(evaluation::CellRegion::new([0, 0], [1, count])),
        grid: evaluation::Grid::axis_aligned([0.; 2], [1.; 2]),
    })
}

struct CorrectedSites {
    domain: evaluation::Domain,
    points: Vec<DVec3>,
}

impl evaluation::Source for CorrectedSites {
    fn domain(&self) -> evaluation::Domain {
        self.domain
    }

    fn read(
        &self,
        region: evaluation::CellRegion,
    ) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let region = crate::geometry::source_region(region)?;
        let mut pixels = Vec::with_capacity(region.height as usize);
        for y in region.y..region.y + region.height {
            let point = self.points[y as usize];
            let rgb = point.as_vec3();
            // Density handles nonpositive light after the material's channel combination.
            if !rgb.is_finite() {
                return Err(Error::InvalidParameter(
                    "analysis corrected camera samples exceed the f32 domain",
                )
                .into());
            }
            pixels.push([rgb.x, rgb.y, rgb.z, 0.]);
        }
        Ok(pixels)
    }
}

struct ResponseModel<'a> {
    context: &'a evaluation::Context,
    queue: &'a crate::gpu::submission::Queue,
}

impl<'a> ResponseModel<'a> {
    fn new(context: &'a evaluation::Context, queue: &'a crate::gpu::submission::Queue) -> Self {
        Self { context, queue }
    }

    fn measure(
        &self,
        frames: &[FrameSamples<'_>],
        cancelled: &impl Fn() -> bool,
        response: impl Fn(
            evaluation::Value,
            crate::processing::InputBasis,
        ) -> Result<evaluation::Value, Error>,
    ) -> Result<Option<Vec<Vec<DVec3>>>, Error> {
        let mut measured = Vec::with_capacity(frames.len());
        for frame in frames {
            if cancelled() {
                return Ok(None);
            }
            if frame.picture.is_empty() {
                measured.push(Vec::new());
                continue;
            }
            if frame.picture.len() > MAX_SAMPLES_PER_FRAME {
                return Err(Error::InvalidParameter(
                    "roll analysis sample budget exceeded",
                ));
            }
            let camera = evaluation::source(Arc::new(CorrectedSites {
                domain: site_domain(frame.picture.len())?,
                points: frame.picture.to_vec(),
            }));
            let image = response(camera, frame.scan_basis)?;
            let Some(values) = self.read_rgb(image, &mut || cancelled())? else {
                return Ok(None);
            };
            measured.push(values);
        }
        Ok(Some(measured))
    }

    fn read_rgb(
        &self,
        image: evaluation::Value,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        let domain = image.domain();
        let bounds = domain.finite()?;
        let count = bounds.height as usize;
        let request = self.context.request(
            image,
            evaluation::Region {
                bounds,
                grid: domain.grid,
            },
            BUDGET,
        )?;
        let cancelled = RefCell::new(cancelled);
        let interrupted = Cell::new(false);
        let mut output = Vec::with_capacity(count);
        let result = self.context.read(
            self.queue,
            &request,
            || interrupted.get() || (**cancelled.borrow_mut())(),
            |block, pixels| {
                let block = crate::geometry::source_region(block)?;
                if block.x != 0
                    || block.width != 1
                    || block.y as usize != output.len()
                    || pixels.len() != block.height as usize
                {
                    return Err(
                        Error::InvalidParameter("camera sample response changed order").into(),
                    );
                }
                for pixel in pixels {
                    if (**cancelled.borrow_mut())() {
                        interrupted.set(true);
                        return Ok(());
                    }
                    let rgb = DVec3::new(
                        f64::from(pixel[0]),
                        f64::from(pixel[1]),
                        f64::from(pixel[2]),
                    );
                    if !rgb.is_finite() || !pixel[3].is_finite() || pixel[3] < 0. {
                        return Err(Error::NumericalOverflow.into());
                    }
                    output.push(rgb);
                }
                Ok(())
            },
        )?;
        if result.is_none() || interrupted.get() {
            return Ok(None);
        }
        if output.len() != count {
            return Err(Error::InvalidParameter("camera response omitted samples"));
        }
        Ok(Some(output))
    }
}
