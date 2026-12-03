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
    let raster = crate::acquisition::raster::Raster::frame(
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
        crate::photographic::parameters::ProcessingParameters::source_with_matrix(matrix).unwrap(),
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
        let expected = matrix * glam::DVec3::new(input[0] as f64, input[1] as f64, input[2] as f64);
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
