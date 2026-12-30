//! Present a queue-ready scope trace directly in egui's composite target.

use antitone::{Error, evaluation::GpuImage, scopes::BINS};

pub(super) struct TraceDisplay(wgpu::RenderPipeline);

impl TraceDisplay {
    pub(super) async fn new(device: &wgpu::Device) -> Result<Self, Error> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scope trace"),
            source: wgpu::ShaderSource::Wgsl(include_str!("trace.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scope trace"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("BINS", f64::from(BINS))],
                    ..Default::default()
                },
                targets: &[Some(wgpu::TextureFormat::Rgba16Float.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        if let Some(error) = scope.pop().await {
            return Err(Error::Gpu(error.to_string()));
        }
        Ok(Self(pipeline))
    }

    /// Bind all planes of the trace once, independent of the selected view.
    pub(super) fn bind(
        &self,
        device: &wgpu::Device,
        image: &GpuImage,
        monochrome: bool,
    ) -> TracePaint {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scope trace"),
            layout: &self.0.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: image.buffer().as_entire_binding(),
            }],
        });
        TracePaint {
            pipeline: self.0.clone(),
            group,
            channel: TraceChannel::Rgb,
            monochrome,
        }
    }
}

/// The draw instance encodes the channel above the low monochrome bit.
#[derive(Clone, Copy)]
#[repr(u32)]
pub(super) enum TraceChannel {
    Rgb = 0,
    Luma = 1,
    Warmth = 2,
    Tint = 3,
    DisplayVector = 4,
    SceneVector = 5,
}

#[derive(Clone)]
pub(super) struct TracePaint {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    channel: TraceChannel,
    monochrome: bool,
}

impl TracePaint {
    pub(super) fn channel(&self, channel: TraceChannel, monochrome: bool) -> Self {
        Self {
            channel,
            monochrome: self.monochrome || monochrome,
            ..self.clone()
        }
    }
}

impl egui_wgpu::CallbackTrait for TracePaint {
    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        // The instance index selects a channel without updating shared GPU state.
        let instance = (self.channel as u32) * 2 + u32::from(self.monochrome);
        pass.draw(0..3, instance..instance + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use antitone::evaluation::{
        self, CellRegion, Domain, Grid, Region, RetainedKey, Source, Tiling,
    };
    use egui_wgpu::CallbackTrait;
    use std::sync::Arc;

    struct Marker;

    impl Source for Marker {
        fn domain(&self) -> Domain {
            Domain {
                bounds: Some(CellRegion::new([0, 0], [BINS, BINS * 2])),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }

        fn identity(&self) -> Option<RetainedKey> {
            Some(RetainedKey::new("scope trace marker"))
        }

        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, evaluation::Error> {
            Ok((region.y..region.bottom())
                .flat_map(|y| {
                    (region.x..region.right()).map(move |x| match (x, y) {
                        (29, 103) => [0.125, 0.25, 0.5, 0.75],
                        (31, 103) => [0.5, 0.5, 0.5, 0.125],
                        (29, 359) => [0.5, 0.25, 0.125, 0.375],
                        _ => [0.; 4],
                    })
                })
                .collect())
        }
    }

    fn marker_paint(device: &wgpu::Device, queue: &antitone::gpu::submission::Queue) -> TracePaint {
        let context = evaluation::Context::new(device, Default::default());
        let domain = Marker.domain();
        let region = Region {
            bounds: domain.finite().unwrap(),
            grid: domain.grid,
        };
        let request = context
            .request(
                evaluation::source(Arc::new(Marker)),
                region,
                Tiling { tile: [BINS; 2] },
            )
            .unwrap();
        let trace = context
            .request_image_on_worker(request, queue, || false)
            .unwrap();
        let display = pollster::block_on(TraceDisplay::new(device)).unwrap();
        display.bind(device, &trace, false)
    }

    #[test]
    fn channel_selection_preserves_trace_coordinates_and_thin_balance_rows() {
        let (device, queue) = antitone::gpu::test_device();
        let paint = marker_paint(&device, &queue);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("RGB, luma and downsampled balance channels"),
            size: wgpu::Extent3d {
                width: BINS * 4 + 128,
                height: BINS,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            let mut pass = pass.forget_lifetime();
            let side = BINS as f32;
            for (left, width, height, channel) in [
                (0., side, side, TraceChannel::Rgb),
                (side, side, side, TraceChannel::Luma),
                (2. * side, 64., 32., TraceChannel::Warmth),
                (2. * side + 64., 64., 32., TraceChannel::Tint),
                (2. * side + 128., side, side, TraceChannel::DisplayVector),
                (3. * side + 128., side, side, TraceChannel::SceneVector),
            ] {
                let callback = paint.channel(channel, matches!(channel, TraceChannel::Luma));
                pass.set_viewport(left, 0., width, height, 0., 1.);
                let viewport =
                    egui::Rect::from_min_size(egui::pos2(left, 0.), egui::vec2(width, height));
                let info = egui::PaintCallbackInfo {
                    viewport,
                    clip_rect: viewport,
                    pixels_per_point: 1.,
                    screen_size_px: [target.width(), target.height()],
                };
                callback.paint(info, &mut pass, &Default::default());
            }
        }

        let stride = target.width() * 8;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scope trace readback"),
            size: u64::from(stride) * u64::from(target.height()),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(stride),
                    ..Default::default()
                },
            },
            target.size(),
        );
        queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            send.send(result).unwrap()
        });
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receive.recv().unwrap().unwrap();

        let mapped = buffer.get_mapped_range(..).unwrap();
        let pixels: &[[u16; 4]] = bytemuck::cast_slice(&mapped);
        let pixel = |x: u32, y: u32| {
            pixels[(y * target.width() + x) as usize].map(|v| half::f16::from_bits(v).to_f32())
        };
        assert_eq!(pixel(29, 103), [0.125, 0.25, 0.5, 1.]);
        assert_eq!(pixel(BINS + 29, 103), [0.375, 0.375, 0.375, 1.]);
        // The single bin (29, 103) misses both downsampled pixels' centre samples.
        let warm = pixel(2 * BINS + 7, 12);
        let tint = pixel(2 * BINS + 64 + 7, 12);
        assert!(warm[2] > warm[1] && warm[1] > warm[0]);
        assert!(tint[0] > tint[1] && tint[1] > tint[2]);
        assert!(warm[2] > tint[0]);
        let display = 2 * BINS + 128;
        let scene = display + BINS;
        assert_eq!(pixel(display + 31, 103)[0], 0.125);
        assert!(pixel(scene + 31, 103)[0] > pixel(display + 31, 103)[0]);
        let floor = half::f16::from_f32(0.025).to_f32();
        for x in [30, BINS + 30, scene + 30] {
            assert_eq!(pixel(x, 103), [floor, floor, floor, 1.]);
        }
    }
}
