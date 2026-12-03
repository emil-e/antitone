use super::*;
use crate::{
    acquisition::camera::ProcessingSource, photographic::graph::test_support::CameraFixture,
    photographic::parameters::ProcessingParameters,
};

#[test]
fn resident_flat_field_uses_original_pixel_centres_before_camera_colour_conversion() {
    pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();

        // Red peaks at the middle column rather than interpolating between the outer
        // corners. Green and blue gains at fractional (u,v) are 1+v and 1+uv.
        let field = FlatField::from_nodes(
            [101, 203, 4, 4],
            [3, 2],
            vec![
                DVec3::ONE,
                DVec3::new(3., 1., 1.),
                DVec3::ONE,
                DVec3::new(1., 2., 1.),
                DVec3::new(3., 2., 1.5),
                DVec3::new(1., 2., 2.),
            ],
        )
        .unwrap();
        let field = Arc::new(GpuFlatField::new(&device, Arc::new(field)).unwrap());
        assert_eq!(field.byte_len(), 6 * 3 * size_of::<f32>() as u64);

        // A 4×4 resident raster samples every second original pixel. Its four inner
        // centres are at 3/8 and 7/8 of the support on each axis; the border is outside.
        let geometry = SourceGeometry::new([99, 201, 8, 8], [4, 4]).unwrap();
        let matrix = DMat3::from_cols(DVec3::Y, DVec3::Z, DVec3::X);
        let source = ProcessingSource::new(
            &device,
            &[[65535, 21845, 43690, 0]; 16],
            matrix,
            Some(geometry),
        )
        .unwrap();
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("corrected inspection pixels"),
            size: 16 * 16,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let camera = CameraFixture::new(&device).await.unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        camera.encode_with_field(
            &device,
            &mut encoder,
            &source,
            &output,
            ProcessingParameters::source(),
            Some(field),
        );
        queue.submit([encoder.finish()]);

        let pixels = crate::evaluation_gpu::read_rgba32f(&device, &queue, &output);
        assert_eq!(pixels.len(), 16);
        for (index, pixel) in pixels.iter().enumerate() {
            let [r, g, b] = match index {
                5 => [2.5, 1.375, 1.140625],
                6 => [1.5, 1.375, 1.328125],
                9 => [2.5, 1.875, 1.328125],
                10 => [1.5, 1.875, 1.765625],
                _ => [1.; 3],
            };
            // Camera RGB is [1, 1/3, 2/3]; the matrix maps corrected RGB to BRG.
            for (actual, expected) in pixel.iter().zip([2. * b / 3., r, g / 3.]) {
                assert!(
                    (*actual - expected).abs() < 1e-6,
                    "pixel {index}: {pixel:?}"
                );
            }
            assert_eq!(pixel[3], 0.);
        }
    });
}
