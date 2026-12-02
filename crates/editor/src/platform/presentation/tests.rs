use super::{Bridge, COMPOSITE_FORMAT};
use crate::platform::windows::sc_rgb_output;
use crate::{
    color::OutputTarget, geometry::TextureMapping, gpu::submission,
    rendering::preview::Presentation,
};
use std::time::Duration;

#[test]
fn sc_rgb_keeps_opaque_photo_absolute_while_ui_white_follows_the_display() {
    pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) = submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let size = wgpu::Extent3d {
            width: 3,
            height: 1,
            depth_or_array_layers: 1,
        };
        let input = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("neutral patch, target red, absent photo"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut presentation = Presentation::new(&device).await.unwrap();
        let mut staged = Bridge::new(
            &device,
            COMPOSITE_FORMAT,
            sc_rgb_output(80.).conversion.unwrap(),
        )
        .for_size(
            &device,
            winit::dpi::PhysicalSize::new(size.width, size.height),
        );
        let output = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scRGB swapchain substitute"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COMPOSITE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 24,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        // Target red converted through standard D65 primaries to scRGB, in 80-nit units.
        let cases = [
            (
                OutputTarget::Rec2020_1000,
                5.,
                6.25,
                [2.0756, -0.1557, -0.0227],
            ),
            (OutputTarget::Srgb, 1., 1.25, [1.25, 0., 0.]),
            (
                OutputTarget::DisplayP3,
                1.,
                1.25,
                [1.5309, -0.0526, -0.0246],
            ),
        ];
        for ((target, level, neutral, red), (nits, ui)) in cases
            .into_iter()
            .flat_map(|case| [(80., 1.), (240., 3.)].map(|white| (case, white)))
        {
            let samples: [[f32; 4]; 3] = [[level, level, level, 1.], [1., 0., 0., 1.], [0.; 4]];
            queue.write_texture(
                input.as_image_copy(),
                bytemuck::cast_slice(&samples),
                wgpu::TexelCopyBufferLayout::default(),
                size,
            );
            let mode = sc_rgb_output(nits);
            presentation.set_composite(mode.linear_srgb_to_composite);
            let photo = presentation
                .bind(&input, target, TextureMapping::IDENTITY)
                .unwrap();
            staged.set_scale(&queue, mode.conversion.unwrap().scale);
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                // White stands for an opaque UI surface under the photo callback.
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: staged.composition(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                photo.paint(&mut pass.forget_lifetime());
            }
            staged.draw(&mut encoder, &output.create_view(&Default::default()));
            encoder.copy_texture_to_buffer(
                output.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout::default(),
                },
                size,
            );
            let submission = queue.submit([encoder.finish()]);
            let (send, recv) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    send.send(result).unwrap()
                });
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(10)),
                })
                .unwrap();
            recv.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
            let bytes = readback.slice(..).get_mapped_range().unwrap();
            let values: Vec<_> = bytes
                .chunks_exact(2)
                .map(|b| half::f16::from_le_bytes([b[0], b[1]]).to_f32())
                .collect();
            let [r, g, b] = red;
            let expected: [f32; 12] = [neutral, neutral, neutral, 1., r, g, b, 1., ui, ui, ui, 1.];
            for (actual, expected) in values.into_iter().zip(expected) {
                // Allow one FP16 step at each attachment without assuming round-to-nearest.
                // The inverse transfer can amplify the first relative error by up to 2.4×.
                let tolerance = 0.0035 * expected.abs() + 0.0001;
                assert!(
                    (actual - expected).abs() <= tolerance,
                    "{target:?}: {actual} vs {expected} at {nits} nits (tolerance {tolerance})"
                );
            }
            drop(bytes);
            readback.unmap();
        }
    });
}
