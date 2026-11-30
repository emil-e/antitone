use wgpu::util::DeviceExt;
use winit::dpi::PhysicalSize;

use super::{COMPOSITE_FORMAT, Conversion};
use crate::gpu::submission::Queue;

pub(super) struct Bridge {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    conversion: Conversion,
    scale: wgpu::Buffer,
}

pub(super) struct StagedBridge {
    pub(super) bridge: Bridge,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

impl Bridge {
    pub(super) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        conversion: Conversion,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("presentation conversion"),
            source: wgpu::ShaderSource::Wgsl(conversion.shader.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("presentation source"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(4),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("presentation conversion"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("presentation conversion"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(conversion.fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let scale = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("presentation conversion scale"),
            contents: bytemuck::bytes_of(&conversion.scale),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        Self {
            pipeline,
            layout,
            format,
            conversion,
            scale,
        }
    }

    pub(super) fn matches(&self, format: wgpu::TextureFormat, conversion: Conversion) -> bool {
        self.format == format && self.conversion.same_shader(conversion)
    }

    pub(super) fn for_size(self, device: &wgpu::Device, size: PhysicalSize<u32>) -> StagedBridge {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("presentation staging"),
            size: wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COMPOSITE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("presentation staging"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.scale.as_entire_binding(),
                },
            ],
        });
        StagedBridge {
            bridge: self,
            view,
            bind,
        }
    }
}

impl StagedBridge {
    pub(super) fn composition(&self) -> &wgpu::TextureView {
        &self.view
    }

    pub(super) fn set_scale(&mut self, queue: &Queue, scale: f32) {
        if self.bridge.conversion.scale != scale {
            queue.write_buffer(&self.bridge.scale, 0, bytemuck::bytes_of(&scale));
            self.bridge.conversion.scale = scale;
        }
    }

    pub(super) fn draw(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("swapchain presentation"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.bridge.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
