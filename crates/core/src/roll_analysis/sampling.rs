//! Select picture and rebate evidence and apply correction at the original sites.
use super::{
    MAX_SAMPLES_PER_FRAME,
    response::{ResponseModel, site_domain},
};
use crate::{
    Error, evaluation, photographic::stages::flat_field::GpuFlatField, scan_regions::Areas,
    source_measurements::SourceGrid, spatial_metadata::SourceRegions,
};
use glam::{DMat3, DVec3};
use std::sync::Arc;

#[cfg(test)]
use crate::capture::LoadedCapture;
#[cfg(any(test, feature = "photo-inference"))]
use crate::processing::NegativeInput;

mod eligibility;
mod selection;
#[cfg(test)]
mod tests;

pub use eligibility::{SamplingEligibility, sampling_inset};
pub use selection::photo_sites;

/// Corrected light and its position on the statistical grid, in raster order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RebateSample {
    pub light: DVec3,
    pub(super) grid: [u32; 2],
}

/// Corrected original-site samples admitted by the captured spatial support.
pub struct FrameMeasurements {
    pub scan_basis: crate::processing::InputBasis,
    pub rebate: Vec<RebateSample>,
    pub picture: Vec<DVec3>,
}

pub struct CameraSampler<'a> {
    input: Arc<SourceGrid>,
    model: ResponseModel<'a>,
    field: Option<Arc<GpuFlatField>>,
}

struct CameraSites {
    input: Arc<SourceGrid>,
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
        (region.y..region.y + region.height)
            .map(|y| {
                let [r, g, b] = self.input.pixel(self.indices[y as usize])?;
                Ok([r, g, b, 0.])
            })
            .collect()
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
        let input = SourceGrid::capture(source, context, gpu, || false)?
            .ok_or(Error::UnusableSample("camera capture cancelled"))?;
        Self::retained(context, gpu, Arc::new(input), field)
    }

    #[cfg(test)]
    pub(crate) fn retained(
        context: &'a evaluation::Context,
        gpu: &'a crate::gpu::submission::Queue,
        input: Arc<SourceGrid>,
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
        input: Arc<SourceGrid>,
        field: Option<Arc<GpuFlatField>>,
    ) -> Result<Self, Error> {
        if let Some(field) = &field {
            field.validate_matrix(DMat3::IDENTITY, input.source_gain())?;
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

    pub fn sample_frame(
        &self,
        scan_basis: crate::processing::InputBasis,
        areas: &Areas,
        regions: Option<&SourceRegions>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<FrameMeasurements>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let active = self.input.area();
        let support = SamplingEligibility::new(active, areas, regions)?;
        let rebate = if support.can_supply_rebate() {
            let Some(samples) = self.sample_rebate(active, |f| support.rebate(f), cancelled)?
            else {
                return Ok(None);
            };
            samples
        } else {
            Default::default()
        };
        let picture = if areas.picture.is_none() {
            Vec::new()
        } else {
            let Some(picture) = self.sample(
                active,
                MAX_SAMPLES_PER_FRAME,
                |f| support.picture(f),
                cancelled,
            )?
            else {
                return Ok(None);
            };
            picture
        };
        Ok(Some(FrameMeasurements {
            scan_basis,
            rebate,
            picture,
        }))
    }

    fn sample(
        &self,
        area: crate::geometry::SourceRegion,
        budget: usize,
        inside: impl FnMut(crate::geometry::SourceRegion) -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        if budget > MAX_SAMPLES_PER_FRAME {
            return Err(Error::InvalidParameter("invalid camera sampling request"));
        }
        let Some(sites) =
            selection::picture_sites(&self.input, area, budget, inside, &mut cancelled)?
        else {
            return Ok(None);
        };
        self.read_centres(sites, &mut cancelled)
    }

    pub(super) fn sample_rebate(
        &self,
        area: crate::geometry::SourceRegion,
        inside: impl FnMut(crate::geometry::SourceRegion) -> bool,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<Vec<RebateSample>>, Error> {
        let Some(sites) = selection::rebate_sites(
            &self.input,
            area,
            MAX_SAMPLES_PER_FRAME,
            inside,
            &mut cancelled,
        )?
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
            .map(|(index, light)| RebateSample {
                light,
                grid: [(index % width) as u32, (index / width) as u32],
            });
        Ok(Some(samples.collect()))
    }

    /// Interpret the selected sites in the order requested by the photo heads.
    #[cfg(any(test, feature = "photo-inference"))]
    pub(super) fn photo_positive(
        &self,
        indices: Vec<usize>,
        negative: NegativeInput,
        scan_basis: crate::processing::InputBasis,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<DVec3>>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let camera = self.gathered(indices)?;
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
