use super::*;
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

fn texture(device: &wgpu::Device, size: [u32; 2]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("acquisition test texture"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

#[test]
fn partial_presentation_maps_coverage_clears_old_padding_and_preserves_supplied_pixels() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let context = renderer.evaluation();
    let full = buffer(&device, &[[9., 9., 9., 8.]; 12]);
    let values = [
        [-0.5, 2., 0.25, 9.],
        [0.5, -1., 3., 12.],
        [1., 0., -2., 0.],
        [2., 0.5, 1., -1.],
    ];
    let expected = [
        [-0.5, 2., 0.25, 1.],
        [0.5, -1., 3., 1.],
        [0.; 4],
        [2., 0.5, 1., -1.],
    ];
    let source = buffer(&device, &values);
    let texture = texture(&device, [4, 3]);
    let output = buffer(&device, &[[0.; 4]; 48]);
    let mut encoder = device.create_command_encoder(&Default::default());
    present_sized(context, &mut encoder, &full, [4, 3], &texture).unwrap();
    present_sized(context, &mut encoder, &source, [2, 2], &texture).unwrap();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &output,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(3),
            },
        },
        wgpu::Extent3d {
            width: 4,
            height: 3,
            depth_or_array_layers: 1,
        },
    );
    context.submit(&queue, encoder, || false).unwrap().unwrap();
    let read = crate::evaluation_gpu::read_rgba32f(&device, &queue, &output);
    for y in 0..3 {
        for x in 0..4 {
            assert_eq!(
                read[y * 16 + x],
                if y < 2 && x < 2 {
                    expected[y * 2 + x]
                } else {
                    [0.; 4]
                }
            );
        }
    }
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, &source),
        values
    );
}
