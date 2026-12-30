use super::*;
use antitone::grade::GradeSettings;
use antitone::photographic::parameters::ProcessingParameters;
use antitone::{
    color::Balance,
    photographic::camera::SourceGeometry,
    photographic::stages::flat_field::GpuFlatField,
    processing::{Calibration, FilmBaseline},
};
use antitone::{
    geometry::TextureMapping, gpu_scopes::display_trace, rendering::preview::CameraCalculation,
};
use antitone_editor::paint::ImagePaint;
use glam::{DMat3, DVec3};

fn paint_pixels(
    device: &wgpu::Device,
    queue: &antitone::gpu::submission::Queue,
    mut encoder: wgpu::CommandEncoder,
    paint: impl FnOnce(&mut wgpu::RenderPass<'static>),
) -> Vec<[f32; 4]> {
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scope presentation regression"),
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = output.create_view(&Default::default());
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        paint(&mut pass.forget_lifetime());
    }
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 256 * 256 * 8,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 8),
                rows_per_image: Some(256),
            },
        },
        output.size(),
    );
    queue.submit([encoder.finish()]);
    let (send, recv) = std::sync::mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |result| {
        send.send(result).unwrap();
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    recv.recv().unwrap().unwrap();
    let mapped = staging.get_mapped_range(..).unwrap();
    let pixels = bytemuck::cast_slice::<u8, u16>(&mapped)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|rgba| std::array::from_fn(|c| half::f16::from_bits(rgba[c]).to_f32()))
        .collect();
    drop(mapped);
    staging.unmap();
    pixels
}

#[test]
fn shared_renderer_keeps_scope_viewer_and_background_image_state_independent() {
    pollster::block_on(async {
        let (device, queue) = device().await;
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let presentation = antitone::rendering::preview::Presentation::new(&device)
            .await
            .unwrap();
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            for viewer_first in [false, true] {
                let field = Arc::new(
                    antitone::flat_field::FlatField::from_nodes(
                        [12, 7, 8, 4],
                        [2, 2],
                        vec![DVec3::new(1.1, 0.9, 1.2); 4],
                    )
                    .unwrap(),
                );
                let calibration = (Calibration {
                    dmin: DVec3::new(0.8, 0.7, 0.9),
                })
                .validate()
                .unwrap();
                let parameters = calculation::photograph_with_field(
                    &device.limits(),
                    calibration,
                    FilmBaseline::default(),
                    antitone::grade::GradingSnapshot::new(vec![]).unwrap(),
                    DMat3::IDENTITY,
                    [12, 7, 8, 4].into(),
                    Some(Arc::new(GpuFlatField::new(&device, field.clone()).unwrap())),
                )
                .unwrap();
                let pixels: Vec<_> = (0..32u16)
                    .map(|i| [2000 + i * 900, 3000 + i * 700, 4000 + i * 1100, 0])
                    .collect();
                let camera = |pixels: &[[u16; 4]]| {
                    Arc::new(
                        CameraCalculation::new_shared(
                            renderer.evaluation().clone(),
                            renderer.looks().clone(),
                            renderer.drt(target),
                            [8, 4],
                            pixels,
                            DMat3::IDENTITY,
                            Some(SourceGeometry::new([12, 7, 8, 4], [8, 4]).unwrap()),
                        )
                        .unwrap(),
                    )
                };
                let image = camera(&pixels);
                let frame = full_frame([8, 4]);
                let settings = Settings {
                    target,
                    plot: Plot::Vector,
                    ..Default::default()
                };
                let paint = async |image: &Arc<CameraCalculation>| {
                    let root = parameters(image).unwrap();
                    let viewer = async || {
                        let rendered = image
                            .request_calculation(&queue, parameters(image).unwrap())
                            .await
                            .unwrap();
                        let draw = ImagePaint::finished_texture(
                            &presentation,
                            &rendered,
                            [0.25, 0., 0.5, 1.],
                        )
                        .unwrap();
                        (rendered, draw)
                    };
                    let scope = || {
                        calculation::trace(
                            renderer.evaluation(),
                            &queue,
                            display_trace(
                                root.clone(),
                                frame.output,
                                TextureMapping::IDENTITY,
                                settings,
                            )
                            .unwrap(),
                        )
                    };
                    assert!(image.latest_texture().is_none());
                    let (rendered, draw, scope) = if viewer_first {
                        let (rendered, draw) = viewer().await;
                        (rendered, draw, scope().await)
                    } else {
                        let scope = scope().await;
                        assert!(
                            image.latest_texture().is_none(),
                            "measuring a photograph does not create a viewer texture"
                        );
                        let (rendered, draw) = viewer().await;
                        (rendered, draw, scope)
                    };
                    assert!(Arc::ptr_eq(&rendered, &image.texture_for(&root).unwrap()));

                    let pixels = paint_pixels(
                        &device,
                        &queue,
                        device.create_command_encoder(&Default::default()),
                        |pass| {
                            calculation::paint_callback(&draw, pass, [256, 256]);
                        },
                    );
                    (rendered, scope, pixels)
                };
                let (rendered, scope, initial_pixels) = paint(&image).await;
                let read = |image| calculation::trace_pixels(&device, &queue, image);
                let initial = read(&scope);
                assert!(initial.iter().any(|pixel| *pixel != initial[0]));

                // Background requests share the evaluator, not the viewer's output.
                let thumbnail = Arc::new(
                    CameraCalculation::new_shared(
                        renderer.evaluation().clone(),
                        renderer.looks().clone(),
                        renderer.drt(target),
                        [4, 2],
                        &[[42000, 12000, 6000, 0]; 8],
                        DMat3::from_diagonal(DVec3::new(0.8, 1.1, 0.9)),
                        None,
                    )
                    .unwrap(),
                );
                let tile = CameraCalculation::new_shared(
                    renderer.evaluation().clone(),
                    renderer.looks().clone(),
                    renderer.drt(target),
                    [8, 4],
                    &[[17000, 24000, 31000, 0]; 32],
                    DMat3::from_diagonal(DVec3::new(1.2, 0.7, 1.1)),
                    None,
                )
                .unwrap();
                let tile_parameters = antitone::grade::GradingSnapshot::new(vec![
                    antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings {
                        wb: Balance {
                            warmth: 0.2,
                            tint: -0.1,
                        },
                        exposure: -1.,
                        ..GradeSettings::default()
                    }),
                ])
                .and_then(|snapshot| {
                    calculation::photograph(
                        &device.limits(),
                        calibration,
                        FilmBaseline::default(),
                        snapshot,
                        DMat3::from_diagonal(DVec3::new(1.2, 0.7, 1.1)),
                        [0, 0, 32, 1].into(),
                    )
                })
                .unwrap();
                let inspection = calculation::inspection(ProcessingParameters::source());
                let thumbnail_root = inspection(&thumbnail).unwrap();
                let thumbnail_texture = thumbnail
                    .request_calculation(&queue, thumbnail_root.clone())
                    .await
                    .unwrap();
                assert_eq!(thumbnail_texture.size(), [4, 2]);
                let tile_texture = tile
                    .request_calculation(&queue, tile_parameters(&tile).unwrap())
                    .await
                    .unwrap();
                assert!(!Arc::ptr_eq(&tile_texture, &rendered));
                let root = parameters(&image).unwrap();
                assert!(Arc::ptr_eq(&rendered, &image.texture_for(&root).unwrap()));
                assert_eq!(read(&scope), initial);

                let replacement = camera(&[[8000, 16000, 24000, 0]; 32]);
                let (updated, new_scope, replacement_pixels) = paint(&replacement).await;
                assert!(!Arc::ptr_eq(&rendered, &updated));
                assert!(
                    initial_pixels != replacement_pixels,
                    "replacement samples must change the viewer"
                );
                assert_ne!(read(&new_scope), initial);
                assert_eq!(
                    read(&scope),
                    initial,
                    "late draws still see the first trace"
                );
            }
        }
    });
}
