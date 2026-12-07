//! Raster adapter for declared GPU work over an explicit image value.

use crate::Error;
#[cfg(test)]
use crate::photographic::graph::authoring::Assembly;
use crate::{evaluation, photographic::raster::Raster};

pub(crate) struct Prepared {
    execution: Option<evaluation::Recorded>,
}

impl Prepared {
    #[cfg(test)]
    pub fn new(device: &wgpu::Device, pipeline: &Assembly, raster: Raster) -> Result<Self, Error> {
        Self::with_context(
            device,
            pipeline,
            raster,
            evaluation::Context::new(device, Default::default()),
        )
    }

    #[cfg(test)]
    pub fn with_context(
        device: &wgpu::Device,
        pipeline: &Assembly,
        raster: Raster,
        context: evaluation::Context,
    ) -> Result<Self, Error> {
        let domain = evaluation::Domain {
            bounds: Some(evaluation::CellRegion::new([0, 0], raster.size())),
            grid: evaluation::Grid::from(raster),
        };
        let root = pipeline.processed(evaluation::writable_input(domain), None)?;
        if pipeline.is_empty() {
            return Ok(Self { execution: None });
        }
        Self::from_composition(device, raster, root, context)
    }

    pub fn from_composition(
        device: &wgpu::Device,
        mut raster: Raster,
        root: evaluation::Value,
        context: evaluation::Context,
    ) -> Result<Self, Error> {
        context.require_device(device)?;
        raster.dimensions[2] = root.domain().grid.coverage;
        let expected = evaluation::Domain {
            bounds: Some(evaluation::CellRegion::new([0, 0], raster.size())),
            grid: evaluation::Grid::from(raster),
        };
        if root.domain().bounds != expected.bounds || !root.domain().same_grid(expected) {
            return Err(Error::InvalidParameter(
                "recorded composition differs from raster",
            ));
        }
        let region = expected.finite()?;
        let request = context.request(
            root,
            evaluation::Region {
                bounds: region,
                grid: expected.grid,
            },
            evaluation::Tiling {
                tile: [region.width, region.height],
            },
        )?;
        let execution = context.record(request, context.materializations(), Vec::new())?;
        Ok(Self {
            execution: Some(execution),
        })
    }

    #[cfg(test)]
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pixels: &wgpu::Buffer,
    ) -> Result<(), Error> {
        if let Some(execution) = &self.execution {
            execution.encode_into(device, encoder, pixels, pixels)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn encode_from(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        input: &wgpu::Buffer,
        destination: &wgpu::Buffer,
    ) -> Result<(), Error> {
        self.execution
            .as_ref()
            .ok_or(Error::InvalidParameter("missing recorded composition"))?
            .encode_into(device, encoder, input, destination)
            .map_err(Into::into)
    }

    pub(crate) fn encode_result(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        destination: &wgpu::Buffer,
    ) -> Result<(), Error> {
        self.execution
            .as_ref()
            .ok_or(Error::InvalidParameter("missing recorded composition"))?
            .encode_result(device, encoder, destination)
            .map_err(Into::into)
    }
}

/// Prepared recording from a supplied image into a resident float texture.
#[cfg(feature = "render")]
pub(crate) struct Texture {
    source: evaluation::SuppliedImage,
    endpoint: evaluation::Value,
    recorded: evaluation::Recorded,
}

#[cfg(feature = "render")]
impl Texture {
    pub(crate) fn new(
        context: &evaluation::Context,
        device: &wgpu::Device,
        source: evaluation::SuppliedImage,
        endpoint: evaluation::Value,
        destination: &wgpu::Texture,
    ) -> Result<Self, Error> {
        context.require_device(device)?;
        let layout = source.layout();
        if layout.format != evaluation::ImageFormat::Rgba32Float {
            return Err(Error::InvalidParameter("invalid rendered source storage"));
        }
        let region = layout.region;
        let request = context.request(
            endpoint.clone(),
            evaluation::Region {
                bounds: region,
                grid: layout.domain.grid,
            },
            evaluation::Tiling {
                tile: [region.width, region.height],
            },
        )?;
        let recorded = context.record_to_texture(
            request,
            context.materializations(),
            vec![source.clone()],
            destination,
            super::attachment::pixels(endpoint.domain().grid),
        )?;
        Ok(Self {
            source,
            endpoint,
            recorded,
        })
    }

    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), Error> {
        self.recorded
            .encode_work(device, encoder, &[self.source.pixels()])?;
        Ok(())
    }

    pub(crate) fn byte_len(&self) -> u64 {
        self.recorded.byte_len()
    }

    pub(crate) fn endpoint(&self) -> &evaluation::Value {
        &self.endpoint
    }
}

#[cfg(all(test, feature = "project"))]
mod tests {
    use super::*;
    use crate::evaluation::*;
    use wgpu::util::DeviceExt;

    fn buffer(device: &wgpu::Device, values: &[[f32; 4]]) -> wgpu::Buffer {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("acquisition test pixels"),
            contents: bytemuck::cast_slice(values),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        })
    }

    #[test]
    fn inspection_transforms_only_covered_signed_hdr_light_and_preserves_metadata() {
        let (device, queue, renderer) = crate::photographic::test_support::render_context();
        let raster = crate::photographic::raster::Raster::frame(
            crate::frame_raster::FrameRaster::full(
                crate::geometry::Composition::new(
                    [11, 17, 3, 2].into(),
                    Default::default(),
                    Default::default(),
                )
                .unwrap(),
            )
            .unwrap(),
        );
        let domain = Domain {
            bounds: Some([0, 0, 3, 2].into()),
            grid: Grid::from(raster),
        };
        let values = [
            [-0.5, 2., 0.25, 9.],
            [4., -2., 3., 0.],
            [0., 0., 0., 8.],
            [2., 0.5, -1., 15.],
            [1., 3., 2., 0.],
            [-1., 0.25, 2., 8.],
        ];
        let source = buffer(&device, &values);
        let output = buffer(&device, &[[0.; 4]; 6]);
        let matrix = glam::DMat3::from_cols(
            glam::DVec3::new(1.5, 0.25, -0.125),
            glam::DVec3::new(0.125, 0.5, 0.25),
            glam::DVec3::new(-0.25, 0.125, 2.),
        );
        let root = crate::photographic::stages::interpretation::inspect_filtered(
            borrowed_input(domain),
            crate::photographic::parameters::ProcessingParameters::source_with_matrix(matrix)
                .unwrap(),
        )
        .unwrap();
        let prepared =
            Prepared::from_composition(&device, raster, root, renderer.evaluation.clone()).unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        prepared
            .encode_from(&device, &mut encoder, &source, &output)
            .unwrap();
        renderer
            .evaluation
            .submit(&queue, encoder, || false)
            .unwrap()
            .unwrap();
        for (actual, input) in crate::evaluation_gpu::read_rgba32f(&device, &queue, &output)
            .iter()
            .zip(values)
        {
            if input[3] as u32 & 8 == 0 {
                assert_eq!(*actual, [0.; 4]);
                continue;
            }
            let expected =
                matrix * glam::DVec3::new(input[0] as f64, input[1] as f64, input[2] as f64);
            assert_eq!(actual[3], input[3]);
            for c in 0..3 {
                assert!((actual[c] as f64 - expected[c]).abs() < 2e-5);
            }
        }
        assert_eq!(
            crate::evaluation_gpu::read_rgba32f(&device, &queue, &source),
            values
        );
    }
}
