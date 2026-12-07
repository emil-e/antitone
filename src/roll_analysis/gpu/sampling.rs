//! Original-coordinate camera samples from the shared, source-owned analysis raster.
use super::*;
use crate::{
    photographic::camera::ProcessingSource, photographic::stages::flat_field::GpuFlatField,
    roll_analysis::AnalysisSamples, scan::AnalysisInput,
};

#[cfg(test)]
use crate::scan::DevelopedSource;

#[cfg(test)]
mod spatial;
#[cfg(test)]
mod tests;

const BUDGET: evaluation::Tiling = evaluation::Tiling { tile: [1, 8192] };

pub struct PreviewSamples {
    pub size: [usize; 2],
    pub lo: [u32; 2],
    pub hi: [u32; 2],
    pub camera: Vec<DVec3>,
}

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
        let region = crate::geometry::SourceRegion::try_from(region)?;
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
            field.validate_matrix(glam::DMat3::IDENTITY, crate::processing::MAX_SOURCE_GAIN)?;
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
    ) -> Result<Option<AnalysisSamples>, Error> {
        if budget > crate::roll_analysis::MAX_SAMPLES_PER_FRAME {
            return Err(Error::InvalidParameter("invalid camera sampling request"));
        }

        let Some(selected) = self.input.select(area, budget, inside, &mut cancelled)? else {
            return Ok(None);
        };
        if selected.is_empty() {
            return Ok(Some(AnalysisSamples::default()));
        }
        let positions = selected
            .iter()
            .map(|&i| self.input.position(i))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self
            .read_centres(selected, &mut cancelled)?
            .map(|pixels| AnalysisSamples {
                attempted: pixels.len(),
                pixels,
                positions,
            }))
    }

    pub fn preview_centres(
        &self,
        area: crate::geometry::SourceRegion,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<PreviewSamples>, Error> {
        let view = self.input.window(area, 384)?;
        let size = view.size();
        let lo = self.input.position(view.index(0))?;
        let hi = self.input.position(view.index(size[0] * size[1] - 1))?;
        let indices = (0..size[0] * size[1]).map(|i| view.index(i)).collect();
        Ok(self
            .read_centres(indices, cancelled)?
            .map(|camera| PreviewSamples {
                size,
                lo,
                hi,
                camera,
            }))
    }

    fn read_centres(
        &self,
        indices: Vec<usize>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        let count = indices.len();
        let image = self.gathered(indices)?;
        let request = self.context.request(
            image.clone(),
            evaluation::Region {
                bounds: image.domain().finite()?,
                grid: image.domain().grid,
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
                let block = crate::geometry::SourceRegion::try_from(block)?;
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
                    if !rgb.is_finite() {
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
