use crate::Error;
use crate::gpu::instance;
use crate::photographic::camera::ProcessingSource;
use crate::photographic::camera::SourceGeometry;
use crate::photographic::graph::test_support::CameraFixture;
use crate::photographic::parameters::CameraMatrix;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::parameters::matrix_columns;
use crate::photographic::stages::grading::Grading;
use crate::photographic::stages::interpretation::InputTransform;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::processing::{FilmBaseline, InputSettings};
use crate::{
    adjustment_layers::AdjustmentLayer,
    color::Balance,
    geometry::SourceRegion,
    grade::{GradeSettings, GradingSnapshot},
    processing::{Calibration, NegativeInput, Response},
};
use glam::{DMat3, DVec3, Vec4};
use std::sync::Arc;

mod adjustment_layer_performance;
mod camera_raw;
mod gpu_adjustment_layers;
mod gpu_continuous;
mod gpu_film_response;
mod gpu_processing;
mod lens_precision;

#[test]
fn source_inspection_is_zero_default_and_changes_only_the_source_post_matrix() {
    let base = ProcessingParameters::source();
    assert_eq!(
        bytemuck::bytes_of(&base),
        bytemuck::bytes_of(&ProcessingParameters::source_inspection(0.).unwrap())
    );
    for exposure in [-16.0_f64, -2., 2., 16.] {
        let gain = exposure.exp2();
        let adjusted = ProcessingParameters::source_inspection(exposure).unwrap();
        assert_eq!(adjusted.post, matrix_columns(DMat3::IDENTITY * gain));
        let mut unchanged = adjusted;
        unchanged.post = base.post;
        assert_eq!(bytemuck::bytes_of(&unchanged), bytemuck::bytes_of(&base));
    }
    for exposure in [f64::NAN, f64::INFINITY, -17., 17.] {
        assert!(ProcessingParameters::source_inspection(exposure).is_err());
    }
}

#[test]
fn source_preview_applies_the_viewing_transform_and_relative_exposure_only() {
    let transform = DMat3::from_cols(
        DVec3::new(1.4, 0.1, -0.05),
        DVec3::new(-0.2, 1.1, 0.05),
        DVec3::new(0.1, -0.1, 0.8),
    );
    let base = ProcessingParameters::source();
    for exposure in [-16.0_f64, -2., 0., 2., 16.] {
        let adjusted = ProcessingParameters::source_preview(exposure, transform).unwrap();
        assert_eq!(
            adjusted.post,
            matrix_columns(transform * (2. * exposure.exp2()))
        );
        let mut unchanged = adjusted;
        unchanged.post = base.post;
        assert_eq!(bytemuck::bytes_of(&unchanged), bytemuck::bytes_of(&base));
    }
    for exposure in [f64::NAN, f64::INFINITY, -17., 17.] {
        assert!(ProcessingParameters::source_preview(exposure, transform).is_err());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn source_inspection_gpu_matches_scaled_camera_to_ap1_with_zero_diagnostic_flags() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let codes = [
            [16384, 8192, 4096, 0],
            [0, 0, 0, 5432],
            [65535, 65535, 65535, 0],
            [4000, 16000, 8000, 65535],
        ];
        let matrix = DMat3::from_cols(
            DVec3::new(0.6, 0.02, -0.01),
            DVec3::new(0.4, 1.2, -0.15),
            DVec3::new(0., -0.22, 1.16),
        );
        let source = ProcessingSource::new(&device, &codes, matrix, None).unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cases = [-16.0_f64, -2., 0., 2., 16.]
            .into_iter()
            .flat_map(|exposure| {
                [
                    (
                        ProcessingParameters::source_inspection(exposure).unwrap(),
                        exposure.exp2(),
                    ),
                    (
                        ProcessingParameters::source_preview(exposure, DMat3::IDENTITY).unwrap(),
                        2. * exposure.exp2(),
                    ),
                ]
            });
        let transform = DMat3::from_cols(
            DVec3::new(1.4, 0.1, -0.05),
            DVec3::new(-0.2, 1.1, 0.05),
            DVec3::new(0.1, -0.1, 0.8),
        );
        let cases = cases
            .map(|(parameters, gain)| (parameters, DMat3::IDENTITY * gain))
            .chain([(
                ProcessingParameters::source_preview(0.37, transform).unwrap(),
                transform * (2. * 0.37_f64.exp2()),
            )]);
        for (parameters, post) in cases {
            let mut encoder = device.create_command_encoder(&Default::default());
            kernel.encode(&device, &mut encoder, &source, &output, parameters);
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, 64);
            queue.submit([encoder.finish()]);
            let (send, receive) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    send.send(result).unwrap()
                });
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            receive.recv().unwrap().unwrap();
            let mapped = readback.slice(..).get_mapped_range().unwrap();
            let values: &[Vec4] = bytemuck::cast_slice(&mapped);
            for (pixel, actual) in codes.iter().zip(values) {
                let camera = DVec3::new(pixel[0] as f64, pixel[1] as f64, pixel[2] as f64) / 65535.;
                let expected = post * matrix * camera;
                for channel in 0..3 {
                    assert!(
                        (actual[channel] as f64 - expected[channel]).abs()
                            <= 2e-5 + 2e-4 * expected[channel].abs()
                    );
                }
                assert_eq!(actual.w, 0.);
            }
            drop(mapped);
            readback.unmap();
        }
    });
}

#[test]
fn camera_matrix_rejects_nonfinite_and_overflowing_values() {
    for value in [f64::NAN, f64::INFINITY, 1e300] {
        assert!(CameraMatrix::new(DMat3::from_diagonal(DVec3::splat(value))).is_err());
    }
    assert!(CameraMatrix::new(DMat3::IDENTITY).is_ok());
}

#[cfg(target_os = "macos")]
#[test]
fn native_and_continuous_transport_preserve_normalization_and_source_addressing() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        let codes: Vec<_> = (0..=65535u16).map(|v| [v, 65535 - v, v / 2, 0]).collect();
        let continuous: Vec<_> = codes.iter().map(|p| p.map(f32::from)).collect();
        let native = ProcessingSource::new(&device, &codes, DMat3::IDENTITY, None).unwrap();
        let float =
            ProcessingSource::new_continuous(&device, &continuous, DMat3::IDENTITY, None).unwrap();
        assert_eq!(native.byte_len(), codes.len() as u64 * 8);
        assert!(
            ProcessingSource::new(
                &device,
                &codes[..1],
                DMat3::IDENTITY,
                Some(
                    crate::photographic::camera::SourceGeometry::new([0, 0, 2, 1], [2, 1]).unwrap()
                )
            )
            .is_err()
        );
        assert!(ProcessingSource::new(&device, &[], DMat3::IDENTITY, None).is_err());
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: codes.len() as u64 * 16,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: output.size(),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut previous = None;
        for source in [&native, &float] {
            let mut encoder = device.create_command_encoder(&Default::default());
            kernel.encode(
                &device,
                &mut encoder,
                source,
                &output,
                ProcessingParameters::source(),
            );
            encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, output.size());
            queue.submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            readback.map_async(wgpu::MapMode::Read, .., move |r| tx.send(r).unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            rx.recv().unwrap().unwrap();
            let mapped = readback.get_mapped_range(..).unwrap();
            let data: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
            for (pixel, code) in data.iter().zip(&codes) {
                for c in 0..3 {
                    // Half a native code distinguishes source/normalization mistakes from f32 rounding.
                    assert!((pixel[c] * 65535. - f32::from(code[c])).abs() < 0.5);
                }
                assert_eq!(pixel[3], 0.);
            }
            if let Some(previous) = &previous {
                assert_eq!(
                    data, previous,
                    "integer samples must not depend on transport"
                );
            } else {
                previous = Some(data.to_vec());
            }
            drop(mapped);
            readback.unmap();
        }
    });
}

#[test]
fn camera_sample_validation_checks_each_channel_and_incomplete_vector_tail() {
    let maximum = crate::source::MAX_CAMERA_SOURCE_CODE;
    let mut pixels = vec![[0., maximum, -0., 1.]; 65];
    assert!(ProcessingSource::validate_continuous(&pixels).is_ok());
    for index in [0, 7, 64] {
        for channel in 0..4 {
            let original = pixels[index][channel];
            for value in [
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                -1.,
                maximum.next_up(),
            ] {
                pixels[index][channel] = value;
                assert!(
                    ProcessingSource::validate_continuous(&pixels).is_err(),
                    "index={index} channel={channel} value={value}"
                );
            }
            pixels[index][channel] = original;
        }
    }
}

#[test]
fn packed_camera_constants_do_not_stand_in_for_a_captured_photograph() {
    pollster::block_on(async {
        let adapter = instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, _queue) =
            crate::gpu::submission::request_device(&adapter, &Default::default())
                .await
                .unwrap();
        let fixture = CameraFixture::new(&device).await.unwrap();
        let source =
            ProcessingSource::new(&device, &[[20000, 30000, 40000, 0]], DMat3::IDENTITY, None)
                .unwrap();
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let parameters = ProcessingParameters::interpret(
            InputSettings::Digital {},
            Default::default(),
            DMat3::IDENTITY,
        )
        .unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        assert!(matches!(
            fixture.encode_grade(
                &device,
                &mut encoder,
                &source,
                &output,
                &AuthoredPhotograph::from(parameters)
            ),
            Err(Error::InvalidParameter(
                "photographic input requires captured interpretation and grading"
            ))
        ));
    });
}

#[test]
fn one_photographic_grade_runs_on_independently_resolved_digital_and_negative_inputs() {
    pollster::block_on(async {
        let adapter = instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        let area = SourceRegion::from([0, 0, 2, 1]);
        let roll = FilmBaseline {
            exposure: 0.5,
            ..Default::default()
        };
        let layers = GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
            exposure: 0.25,
            ..Default::default()
        })])
        .unwrap();
        let grade = Arc::new(Grading::new(&device.limits(), roll, layers, area).unwrap());
        let negative = InputSettings::from(NegativeInput {
            calibration: Calibration {
                dmin: DVec3::splat(0.8),
            },
            response: Response {
                toe: 1.,
                shoulder: 0.,
            },
            gamma: 1.,
            gamma_balance: Balance::default(),
        });
        let pixels = [[0.9_f32, 0.015, 0.11, 0.], [0.04, 0.3, 0.21, 0.]]
            .map(|p| [p[0] * 65535., p[1] * 65535., p[2] * 65535., 0.]);
        let bytes = (pixels.len() * 16) as u64;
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
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut saw_signed = false;
        let mut saw_hdr = false;
        for input in [InputSettings::Digital {}, negative] {
            for matrix in [
                DMat3::from_diagonal(DVec3::new(0.8, 1.1, 0.7)),
                DMat3::from_cols(
                    DVec3::new(1., 0., -0.2),
                    DVec3::new(-0.3, 1., 0.),
                    DVec3::new(0., 0., 1.5),
                ),
            ] {
                let cases = [
                    (SourceGeometry::new([0, 0, 2, 1], [2, 1]).unwrap(), area),
                    #[cfg(all(feature = "raw", feature = "export"))]
                    (
                        SourceGeometry::original_pair([[4, 4], [5, 5]], [1, 1]).unwrap(),
                        [0, 0, 8, 8].into(),
                    ),
                ];
                for (geometry, source_area) in cases {
                    let program = InputTransform::new(&input, matrix).unwrap();
                    let source = program
                        .source_continuous(&device, &pixels, Some(geometry))
                        .unwrap();
                    let pipeline =
                        AuthoredPhotograph::compose(program.clone(), grade.clone(), source_area)
                            .unwrap();
                    let mut encoder = device.create_command_encoder(&Default::default());
                    kernel
                        .encode_grade(&device, &mut encoder, &source, &output, &pipeline)
                        .unwrap();
                    encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, bytes);
                    let submission = queue.submit([encoder.finish()]);
                    let (tx, rx) = std::sync::mpsc::channel();
                    readback
                        .slice(..)
                        .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
                    device
                        .poll(wgpu::PollType::Wait {
                            submission_index: Some(submission),
                            timeout: Some(std::time::Duration::from_secs(10)),
                        })
                        .unwrap();
                    rx.recv_timeout(std::time::Duration::from_secs(2))
                        .unwrap()
                        .unwrap();
                    {
                        let mapped = readback.slice(..).get_mapped_range().unwrap();
                        let actual: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
                        for (actual, code) in actual.iter().zip(pixels) {
                            let camera = DVec3::new(
                                f64::from(code[0]),
                                f64::from(code[1]),
                                f64::from(code[2]),
                            ) / 65535.;
                            let positive = if input.is_negative() {
                                let divisor = (10_f64.powf(0.15) - 1.) * 6.942004590872447 / 0.18;
                                if camera.max_element() > 0.8 {
                                    DVec3::ZERO
                                } else {
                                    camera.map(|v| (0.8 / v - 1.) / divisor)
                                }
                            } else {
                                camera
                            };
                            let expected = matrix * positive * 0.75_f64.exp2();
                            saw_signed |= expected.min_element() < 0.;
                            saw_hdr |= expected.max_element() > 1.;
                            for c in 0..3 {
                                assert!(
                                    (f64::from(actual[c]) - expected[c]).abs()
                                        < 3e-5 + 3e-5 * expected[c].abs(),
                                    "{input:?} channel{c}: {actual:?} vs {expected:?}"
                                );
                            }
                        }
                    }
                    readback.unmap();
                    #[cfg(all(feature = "raw", feature = "export"))]
                    if geometry.is_pair() {
                        let source = program
                            .source_continuous(
                                &device,
                                &pixels,
                                Some(
                                    SourceGeometry::original_pair(
                                        [[0, 0], [source_area.width, 0]],
                                        [1, 1],
                                    )
                                    .unwrap(),
                                ),
                            )
                            .unwrap();
                        assert!(
                            pipeline.require_source(&source).is_err(),
                            "pairs must remain within the actual composed source, not the grade's old extent"
                        );
                    }
                }
            }
        }
        assert!(
            saw_signed && saw_hdr,
            "controls must exercise signed and highlight-headroom working values"
        );
    });
}
