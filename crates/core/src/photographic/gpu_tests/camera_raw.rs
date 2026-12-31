#![cfg(all(feature = "raw", feature = "gpu", target_os = "macos"))]
use crate::photographic::graph::test_support::CameraFixture;
use crate::raw_test_support::train_raw;
use antitone as api;
use antitone::grade::GradeSettings;
use glam::Vec4;
use {
    crate::photographic::camera::ProcessingSource,
    api::{
        color::Balance,
        processing::{FilmBaseline, NegativeInput},
    },
};

#[test]
#[ignore = "read-only local train RAW and diagnostic calibration; run explicitly in release"]
fn train_native_source_and_gpu_match_scalar_with_unchanged_numerical_gate() {
    let (device, queue) = crate::gpu::test_device();
    let context = crate::evaluation::Context::new(&device, Default::default());
    let (train, cal) = train_raw::load(&context, &queue);
    let area = train.area();
    let size = crate::scan::CaptureProxy::dimensions_for(area).unwrap();
    let samples = crate::photographic::camera::read(
        &context,
        &queue,
        crate::photographic::camera::camera_source(&train).unwrap(),
        area,
        size,
        || false,
    )
    .unwrap();
    let roll = FilmBaseline {
        exposure: 0.5,
        ..FilmBaseline::default()
    };
    let mut input = NegativeInput::from(cal);
    input.set_gamma_balance(Balance {
        warmth: 0.17,
        tint: -0.11,
    });
    let photo = GradeSettings {
        exposure: 0.25,
        wb: Balance {
            warmth: -0.15,
            tint: 0.12,
        },
        ..GradeSettings::default()
    };
    let pipeline = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(photo),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            input,
            roll,
            layers,
            train.info().transforms.unity,
        )
    })
    .unwrap();
    pollster::block_on(async {
        let source = ProcessingSource::new_continuous(
            &device,
            &samples,
            train.info().transforms.unity,
            None,
        )
        .unwrap();
        assert_eq!(source.byte_len(), samples.len() as u64 * 16);
        let kernel = CameraFixture::new(&device).await.unwrap();
        let grade = antitone::photographic::test_inputs::AuthoredPhotograph::new(
            &device.limits(),
            input,
            roll,
            antitone::grade::GradingSnapshot::new(vec![
                antitone::adjustment_layers::AdjustmentLayer::global(photo),
            ])
            .unwrap(),
            train.info().transforms.unity,
            [0, 0, samples.len() as u32, 1].into(),
        )
        .unwrap();
        let bytes = samples.len() as u64 * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        kernel
            .encode_grade(&device, &mut encoder, &source, &output, &grade)
            .unwrap();
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
        queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| send.send(r).unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        receive.recv().unwrap().unwrap();
        let mapped = readback.slice(..).get_mapped_range().unwrap();
        let actual: &[Vec4] = bytemuck::cast_slice(&mapped);
        let mut worst = 0_f64;
        for (code, actual) in samples.iter().zip(actual) {
            let camera = glam::DVec3::new(code[0] as f64, code[1] as f64, code[2] as f64);
            let reference = pipeline.apply(camera, [0, 0]).unwrap();
            assert_eq!(actual.w, 0.);
            for c in 0..3 {
                let ratio = (actual[c] as f64 - reference.rgb[c]).abs()
                    / (2e-5 + 2e-4 * reference.rgb[c].abs());
                assert!(
                    actual[c].is_finite() && ratio <= 1.,
                    "camera={camera:?} actual={actual:?} reference={reference:?}"
                );
                worst = worst.max(ratio);
            }
        }
        println!(
            "train camera light samples={} worst tolerance multiple={worst:.9e}; diagnostic anchors, not photographic calibration",
            samples.len()
        );
    });
}
