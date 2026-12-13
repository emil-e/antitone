//! Transfer and pack display samples into caller-owned GPU storage.
use crate::{Error, rendering::OutputTarget};
use wgpu::util::DeviceExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Depth {
    Eight,
    Sixteen,
}

impl Depth {
    pub(crate) fn bytes_per_pixel(self) -> u64 {
        match self {
            Self::Eight => 4,
            Self::Sixteen => 8,
        }
    }

    fn max_code(self) -> u32 {
        match self {
            Self::Eight => 255,
            Self::Sixteen => 65535,
        }
    }
}

pub(crate) struct Packer {
    pipeline: wgpu::ComputePipeline,
    pub(crate) target: OutputTarget,
    pub(crate) depth: Depth,
}

impl Packer {
    pub(crate) fn new(
        device: &wgpu::Device,
        target: OutputTarget,
        depth: Depth,
    ) -> Result<Self, Error> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("display sample packing"),
            source: wgpu::ShaderSource::Wgsl(include_str!("display_pack.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("display sample packing"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(Error::Gpu(error.to_string()));
        }
        Ok(Self {
            pipeline,
            target,
            depth,
        })
    }

    pub(crate) fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        input: &wgpu::Buffer,
        output: &wgpu::Buffer,
        count: u32,
    ) -> Result<(), Error> {
        let groups = count.div_ceil(64);
        if count == 0
            || groups > device.limits().max_compute_workgroups_per_dimension
            || input.size() < u64::from(count) * 16
            || output.size() < u64::from(count) * self.depth.bytes_per_pixel()
        {
            return Err(Error::InvalidParameter("invalid display packing unit"));
        }
        let settings = [
            count,
            (self.target.linear_peak() as f32).to_bits(),
            u32::from(self.target.is_hdr()),
            self.depth.max_code(),
        ];
        let parameters = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("display block and transfer settings"),
            contents: bytemuck::cast_slice(&settings),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display packing bindings"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: parameters.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("display transfer and packing"),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(groups, 1, 1);
        Ok(())
    }
}

pub(crate) fn unpack8(words: &[u32]) -> Vec<[u8; 3]> {
    words
        .iter()
        .map(|&word| [word as u8, (word >> 8) as u8, (word >> 16) as u8])
        .collect()
}

pub(crate) fn unpack16(words: &[[u32; 2]]) -> Vec<[u16; 3]> {
    words
        .iter()
        .map(|&[rg, b]| [rg as u16, (rg >> 16) as u16, b as u16])
        .collect()
}

#[cfg(test)]
mod tests;
