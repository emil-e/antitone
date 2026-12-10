#![cfg(all(feature = "raw", feature = "gpu", target_os = "macos"))]
use crate::photographic::graph::test_support::CameraFixture;
use crate::raw_test_support::train_raw;
use antitone as api;
use antitone::adjustment_layers::AdjustmentLayerSettings;
use glam::Vec4;
use {
    crate::photographic::camera::ProcessingSource,
    api::{
        color::Balance,
        processing::{DEFAULT_GAMMA, FilmBaseline, InputSettings, Response},
    },
};

#[test]
#[ignore = "read-only local train RAW and diagnostic calibration; run explicitly in release"]
fn train_native_source_and_gpu_match_scalar_with_unchanged_numerical_gate() {
    let (train, cal) = train_raw::load();
    let (_, _, codes) = train.preview_source(512).unwrap();
    let roll = FilmBaseline {
        exposure: 0.5,
        ..FilmBaseline::default()
    };
    let input = InputSettings::Film {
        interpretation: crate::processing::FilmInterpretation::Negative {
            dmin: Some(cal.dmin),
            response: Response::film(),
            gamma: DEFAULT_GAMMA,
            gamma_balance: Balance {
                warmth: 0.17,
                tint: -0.11,
            },
        },
        noise_reduction: Default::default(),
        flat_field: None,
        baseline: Default::default(),
        scan_orientation: Default::default(),
    };
    let photo = AdjustmentLayerSettings {
        exposure: 0.25,
        wb: Balance {
            warmth: -0.15,
            tint: 0.12,
        },
        ..AdjustmentLayerSettings::default()
    };
    let pipeline = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(photo),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            &input,
            roll,
            layers,
            train.camera_to_ap1(),
        )
    })
    .unwrap();
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let source =
            ProcessingSource::new_continuous(&device, &codes, train.camera_to_ap1(), None).unwrap();
        assert_eq!(source.byte_len(), codes.len() as u64 * 16);
        let kernel = CameraFixture::new(&device).await.unwrap();
        let grade = antitone::photographic::test_inputs::AuthoredPhotograph::new(
            &device.limits(),
            input,
            roll,
            antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
                antitone::adjustment_layers::AdjustmentLayer::global(photo),
            ])
            .unwrap(),
            train.camera_to_ap1(),
            [0, 0, codes.len() as u32, 1].into(),
        )
        .unwrap();
        let bytes = codes.len() as u64 * 16;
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
        for (code, actual) in codes.iter().zip(actual) {
            let camera = glam::DVec3::new(code[0] as f64, code[1] as f64, code[2] as f64) / 65535.;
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
            "train model-4 native RGB16 samples={} worst tolerance multiple={worst:.9e}; diagnostic anchors, not photographic calibration",
            codes.len()
        );
    });
}
