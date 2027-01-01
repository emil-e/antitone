//! Original-coordinate camera samples from the shared, source-owned analysis raster.
use super::*;
use crate::{photographic::stages::flat_field::GpuFlatField, scan::AnalysisInput};

#[cfg(test)]
use crate::scan::LoadedCapture;

#[cfg(test)]
mod tests;

pub struct CameraSampler<'a> {
    input: Arc<AnalysisInput>,
    model: ResponseModel<'a>,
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
        Ok(pixels)
    }
}

impl<'a> CameraSampler<'a> {
    #[cfg(test)]
    pub(crate) fn new(
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        source: &LoadedCapture,
        field: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Result<Self, Error> {
        let input = AnalysisInput::capture(source, context, gpu, || false)?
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
            field.validate_matrix(glam::DMat3::IDENTITY, input.source_gain())?;
        }
        Ok(Self {
            input,
            model: ResponseModel::new(context, gpu),
            field,
        })
    }

    fn gathered(&self, indices: Vec<usize>) -> Result<evaluation::Value, Error> {
        let domain = site_domain(indices.len())?;
        let positions = indices
            .iter()
            .map(|&i| self.input.position(i))
            .collect::<Result<Vec<_>, _>>()?;
        let sites = evaluation::source(Arc::new(CameraSites {
            input: self.input.clone(),
            indices: indices.into(),
            domain,
        }));
        crate::photographic::graph::camera_samples(
            sites,
            self.field.clone(),
            &positions,
            self.input.source_gain(),
        )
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
    ) -> Result<Option<Vec<fit::RebateSample>>, Error> {
        let Some(sites) =
            self.input
                .select_eligible(area, MAX_SAMPLES_PER_FRAME, inside, &mut cancelled)?
        else {
            return Ok(None);
        };
        let Some(light) = self.read_centres(sites.clone(), &mut cancelled)? else {
            return Ok(None);
        };
        let width = self.input.size()[0] as usize;
        let samples = sites
            .into_iter()
            .zip(light)
            .map(|(index, light)| fit::RebateSample {
                light,
                grid: [(index % width) as u32, (index / width) as u32],
            });
        Ok(Some(samples.collect()))
    }

    /// Interpret every site of the direct photo raster, preserving source row order.
    pub fn photo_positive(
        &self,
        negative: NegativeInput,
        scan_basis: crate::processing::InputBasis,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let [width, height] = self.input.size().map(|n| n as usize);
        let camera = self.gathered((0..width * height).collect())?;
        let positive =
            crate::photographic::graph::camera_response::positive(camera, negative, scan_basis)?;
        self.model.read_rgb(positive, cancelled)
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
        self.model.read_rgb(image, cancelled)
    }
}
