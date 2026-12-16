//! Original-coordinate camera samples from the shared, source-owned analysis raster.
use super::*;
use crate::{
    photographic::camera::ProcessingSource, photographic::stages::flat_field::GpuFlatField,
    roll_analysis::MAX_SAMPLES_PER_FRAME, scan::AnalysisInput,
};

#[cfg(test)]
use crate::scan::DevelopedSource;

#[cfg(test)]
mod tests;

const BUDGET: evaluation::Tiling = evaluation::Tiling { tile: [1, 8192] };

pub struct CameraSampler<'a> {
    input: Arc<AnalysisInput>,
    context: &'a evaluation::Context,
    queue: &'a crate::gpu::submission::Queue,
    field: Option<Arc<GpuFlatField>>,
}

struct CameraSites {
    input: Arc<AnalysisInput>,
    indices: Arc<[usize]>,
    domain: evaluation::Domain,
}

impl evaluation::Source for CameraSites {
    fn domain(&self) -> evaluation::Domain {
        self.domain
    }

    fn read(
        &self,
        region: evaluation::CellRegion,
    ) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let region = crate::geometry::source_region(region)?;
        let pixels = (region.y..region.y + region.height)
            .map(|y| self.input.pixel(self.indices[y as usize]))
            .collect::<Result<Vec<_>, _>>()?;
        ProcessingSource::validate_continuous(&pixels)?;
        Ok(pixels)
    }
}

impl<'a> CameraSampler<'a> {
    #[cfg(test)]
    pub(crate) fn new(
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        source: &DevelopedSource,
        field: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Result<Self, Error> {
        let input = AnalysisInput::capture(source, || false)?
            .ok_or(Error::UnusableSample("camera capture cancelled"))?;
        Self::retained(context, gpu, Arc::new(input), field)
    }

    #[cfg(test)]
    pub(crate) fn retained(
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        input: Arc<AnalysisInput>,
        field: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Result<Self, Error> {
        let field = field
            .map(|f| GpuFlatField::new(context.device(), f).map(Arc::new))
            .transpose()?;
        Self::captured(context, gpu, input, field)
    }

    pub fn captured(
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        input: Arc<AnalysisInput>,
        field: Option<Arc<GpuFlatField>>,
    ) -> Result<Self, Error> {
        if let Some(field) = &field {
            field.validate_matrix(glam::DMat3::IDENTITY, crate::source::MAX_SOURCE_GAIN)?;
        }
        Ok(Self {
            input,
            context,
            queue: gpu,
            field,
        })
    }

    fn gathered(&self, indices: Vec<usize>) -> Result<evaluation::Value, Error> {
        let count = u32::try_from(indices.len())
            .ok()
            .filter(|v| *v > 0)
            .ok_or(Error::InvalidParameter("invalid camera sample batch"))?;
        let positions = indices
            .iter()
            .map(|&i| self.input.position(i))
            .collect::<Result<Vec<_>, _>>()?;
        let domain = evaluation::Domain {
            bounds: Some(evaluation::CellRegion::new([0, 0], [1, count])),
            grid: evaluation::Grid::axis_aligned([0.; 2], [1.; 2]),
        };
        let codes = evaluation::source(Arc::new(CameraSites {
            input: self.input.clone(),
            indices: indices.into(),
            domain,
        }));
        crate::photographic::graph::camera_samples(codes, self.field.clone(), &positions)
    }

    pub fn sample(
        &self,
        area: crate::geometry::SourceRegion,
        budget: usize,
        inside: impl FnMut(crate::geometry::SourceRegion) -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        if budget > MAX_SAMPLES_PER_FRAME {
            return Err(Error::InvalidParameter("invalid camera sampling request"));
        }
        let Some(sites) = self.input.select(area, budget, inside, &mut cancelled)? else {
            return Ok(None);
        };
        self.read_centres(sites, &mut cancelled)
    }

    pub(super) fn sample_rebate(
        &self,
        area: crate::geometry::SourceRegion,
        inside: impl FnMut(crate::geometry::SourceRegion) -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        let Some(sites) =
            self.input
                .select_eligible(area, MAX_SAMPLES_PER_FRAME, inside, &mut cancelled)?
        else {
            return Ok(None);
        };
        self.read_centres(sites, &mut cancelled)
    }

    /// Interpret every site of the direct photo raster, preserving source row order.
    pub fn photo_positive(
        &self,
        negative: NegativeInput,
        camera_to_ap1: glam::DMat3,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let [width, height] = self.input.size().map(|n| n as usize);
        let camera = self.gathered((0..width * height).collect())?;
        let positive =
            crate::photographic::graph::camera_response::positive(camera, negative, camera_to_ap1)?;
        self.read_rgb(positive, cancelled)
    }

    fn read_centres(
        &self,
        indices: Vec<usize>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        if indices.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let image = self.gathered(indices)?;
        self.read_rgb(image, cancelled)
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
                    if !rgb.is_finite() || pixel[3] < 0. {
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
