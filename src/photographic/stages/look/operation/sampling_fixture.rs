use super::*;
use crate::evaluation::{Context, Grid, Region, SuppliedImage, borrowed_input};
use crate::evaluation_gpu::read_rgba32f as read_buffer;

pub(crate) fn sample_lut(
    context: &Context,
    queue: &crate::gpu::submission::Queue,
    lut: &Lut3D,
    pixels: &[[f32; 4]],
) -> Vec<[f32; 4]> {
    let device = context.device();
    let size = [pixels.len() as u32, 1];
    let bounds = CellRegion::new([0, 0], size);
    let grid = Grid::axis_aligned([0.; 2], [1.; 2]);
    let domain = Domain {
        bounds: Some(bounds),
        grid,
    };
    let look = Lut::new(device, lut).unwrap();
    let input = borrowed_input(domain);
    let result = Value::from_operation(domain, Some(input.clone()), LookOperation { look });
    let request = context
        .request(result, Region { bounds, grid }, Tiling { tile: size })
        .unwrap();
    // A resident input can carry a nonfinite intermediate into the Look. Host
    // image sources reject nonfinite samples before the operation runs.
    let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Look input probes"),
        contents: bytemuck::cast_slice(pixels),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Look result"),
        size: source.size(),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let supplied = SuppliedImage::resident_buffer(input, bounds, source).unwrap();
    let recorded = context
        .record(request, context.materializations(), vec![supplied])
        .unwrap();
    let mut encoder = device.create_command_encoder(&Default::default());
    recorded
        .encode_result(device, &mut encoder, &output)
        .unwrap();
    queue.submit([encoder.finish()]);
    read_buffer(device, queue, &output)
}
