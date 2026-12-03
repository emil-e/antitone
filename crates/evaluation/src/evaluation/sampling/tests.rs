use super::*;
use wgpu::util::DeviceExt;

#[test]
fn a_texture_sink_can_map_all_four_components_without_a_coverage_policy() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy::default());
    let bounds = CellRegion::new([0, 0], [1, 1]);
    let grid = Grid {
        coverage: 8,
        ..Grid::axis_aligned([0.; 2], [1.; 2])
    };
    let image = borrowed_input(Domain {
        bounds: Some(bounds),
        grid,
    });
    let pixels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(&[-1.5f32, 0.25, 4., 0.]),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let size = wgpu::Extent3d {
        width: 1,
        height: 1,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let request = context
        .request(image, Region { bounds, grid }, Tiling { tile: [1, 1] })
        .unwrap();
    let recorded = context
        .record_to_texture(
            request,
            context.materializations(),
            vec![],
            &texture,
            TextureWrite {
                code: "fn attachment_pixel(p: vec4f, argument: u32) -> vec4f { return p.wzyx + vec4f(f32(argument)); }",
                parameter: 2,
            },
        )
        .unwrap();
    let mut encoder = device.create_command_encoder(&Default::default());
    recorded
        .encode_work(&device, &mut encoder, &[&pixels])
        .unwrap();
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &output,
            layout: Default::default(),
        },
        size,
    );
    queue.submit([encoder.finish()]);
    assert_eq!(read_buffer(&device, &queue, &output), [[2., 6., 2.25, 0.5]]);
}
