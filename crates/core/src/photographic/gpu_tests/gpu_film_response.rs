#![cfg(feature = "gpu")]
use crate::photographic::graph::test_support::CameraFixture;
use crate::photographic::test_inputs::{AuthoredPhotograph, SILVER_SPEED_LIGHT};
use crate::{
    color::Balance,
    gpu::source::ProcessingSource,
    photographic::stages::interpretation::InputTransform,
    processing::{
        Calibration, CaptureSetup, Characteristic, FilmBaseline, InputPipeline, NegativeInput,
        NegativeKind,
    },
};
use antitone::{
    adjustment_layers::AdjustmentLayer,
    grade::{GradeSettings, GradingSnapshot},
};
use glam::{DMat3, DVec3};

#[path = "../../../tests/support/negative_response.rs"]
mod negative_response;
use negative_response::{SPEED_LIGHT, TO_AP1, scan_for_records};

fn read(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    kernel: &CameraFixture,
    source: &ProcessingSource,
    params: &AuthoredPhotograph,
    n: usize,
) -> Vec<[f32; 4]> {
    let size = n as u64 * 16;
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    kernel
        .encode_grade(device, &mut encoder, source, &output, params)
        .unwrap();
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, size);
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    read.map_async(wgpu::MapMode::Read, .., move |r| tx.send(r).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let result = bytemuck::cast_slice::<u8, [f32; 4]>(&mapped).to_vec();
    drop(mapped);
    read.unmap();
    result
}

fn divisor(gamma: f64, toe: f64, shoulder: f64) -> f64 {
    let exponent = toe * 0.10 * std::f64::consts::LN_10 / (gamma - shoulder * 0.10);
    exponent.exp_m1().powf(1. / toe) / SILVER_SPEED_LIGHT
}

#[test]
fn shaped_responses_recover_declared_record_exposures_before_ap1_wb_and_exposure() {
    pollster::block_on(async {
        let adapter = antitone::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let fixture = CameraFixture::new(&device).await.unwrap();
        let wide = [
            DVec3::ZERO,
            DVec3::ONE,
            DVec3::new(0.125, 0.5, 4.),
            DVec3::new(4., 0.125, 0.5),
            DVec3::new(0.25, 2., 1.),
            DVec3::new(1., 0.25, 2.),
        ];
        // Extreme gamma balance can take the wide patches past 7 OD, where
        // the scanner polynomial folds. Exercise those slopes around the ISO
        // speed point instead, then lift them into the working range in grading.
        let near_speed = [
            DVec3::ZERO,
            DVec3::ONE,
            DVec3::new(1., 1.25, 2.),
            DVec3::new(2., 1., 1.25),
            DVec3::new(1.25, 2., 1.),
            DVec3::new(1.5, 1., 2.),
        ]
        .map(|p| p * SPEED_LIGHT);
        let balances = [
            Balance::default(),
            Balance {
                warmth: -1.,
                tint: 1.,
            },
            Balance {
                warmth: 1.,
                tint: -1.,
            },
            Balance {
                warmth: 0.123456789,
                tint: -0.678901234,
            },
        ];
        let mut signed = false;
        let mut hdr = false;
        // Column gains change the supplied camera basis but not its normalized
        // narrowband projection. Applying this matrix to AP1 would fail.
        for gains in [
            DVec3::ONE,
            DVec3::new(1.2, 0.8, 0.6),
            DVec3::new(0.7, 1., 2.),
        ] {
            let matrix = DMat3::from_diagonal(gains);
            for case in 0..120 {
                let calibration = Calibration {
                    // Binary fractions keep the anchor exact through f32 transport.
                    dmin: DVec3::new(0.25, 0.1875, 0.125),
                };
                let gamma_balance = balances[case / 13 % 4];
                let (positives, lift) = if gamma_balance == Balance::default() {
                    (wide, 0.)
                } else {
                    (near_speed, 5.)
                };
                let interpretation = NegativeInput {
                    calibration,
                    characteristic: Characteristic {
                        toe: [1., 1.125, 2.5, 3.875, 4.][case % 5],
                        shoulder: [0., 0.0043210987, 0.02][case / 5 % 3],
                        gamma: [0.4, 0.65, 1.][case / 15 % 3],
                    },
                    kind: NegativeKind::Colour {
                        capture_setup: CaptureSetup::CameraRgb {},
                        gamma_balance,
                    },
                };
                let exposure = [-2., -0.731234567, 0., 2.345678901, 3., 4.][case / 7 % 6] + lift;
                let roll = FilmBaseline {
                    wb: balances[case / 19 % 4],
                    exposure: exposure / 2.,
                };
                let photo = GradeSettings {
                    wb: balances[case / 17 % 4],
                    exposure: exposure / 2.,
                    ..Default::default()
                };
                let input = AuthoredPhotograph::new(
                    &device.limits(),
                    interpretation,
                    roll,
                    GradingSnapshot::new(vec![AdjustmentLayer::global(photo)]).unwrap(),
                    matrix,
                    [0, 0, positives.len() as u32 + 2, 1].into(),
                )
                .unwrap();
                let mut sensors: Vec<_> = positives
                    .iter()
                    .map(|p| scan_for_records(interpretation, *p))
                    .collect();
                sensors.extend([calibration.dmin * 1.1, DVec3::ZERO]);
                let values: Vec<_> = sensors
                    .iter()
                    .map(|p| p.as_vec3().extend(0.).to_array())
                    .collect();
                let source =
                    ProcessingSource::new_continuous(&device, &values, matrix, None).unwrap();
                let actual = read(&device, &queue, &fixture, &source, &input, values.len());
                let transform = antitone::color::wb_matrix(photo.wb).unwrap()
                    * antitone::color::wb_matrix(roll.wb).unwrap()
                    * TO_AP1;
                for (i, expected) in positives.into_iter().enumerate() {
                    let expected = transform * expected * exposure.exp2();
                    signed |= expected.min_element() < 0.;
                    hdr |= expected.max_element() > 1.;
                    assert_eq!(actual[i][3], 0.);
                    let allowed = 2e-5 + 2e-4 * expected.abs().max_element();
                    for c in 0..3 {
                        assert!(
                            actual[i][c].is_finite()
                                && (actual[i][c] as f64 - expected[c]).abs() <= allowed,
                            "case={case} input={i} channel={c}: {:?} vs {expected:?}",
                            actual[i]
                        );
                    }
                }
                let above_base = actual[positives.len()];
                assert_eq!(above_base[3], 0.);
                assert_eq!(above_base, [0.; 4], "above-base neutral maps to black");
                let zero_light = actual[positives.len() + 1];
                assert_eq!(zero_light[3], 0.);
                assert!(
                    zero_light[..3].iter().all(|v| v.is_finite()),
                    "zero-light response remains finite"
                );
            }
        }
        assert!(
            signed && hdr,
            "matrix/WB controls must exercise signed and HDR working output"
        );
    });
}

#[test]
fn captured_light_and_camera_characterize_density_before_balance_and_signed_ap1() {
    pollster::block_on(async {
        let adapter = antitone::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        // Colour probe from the independent simulated scanner fit. Expected
        // AP1 uses the fitted densities, log-opponent offsets and K matrix pair.
        let camera = DMat3::from_cols_array_2d(&[
            [0.8767175580708746, 0.3018477786064227, -0.1785653305505068],
            [-0.02715515093509285, 1.388610987488144, -0.3614556452257823],
            [0.001892225308476811, -0.15268496171037918, 1.15079274266198],
        ])
        .transpose();
        let probe = DVec3::new(0.51, 0.44, 0.38);
        let balance = Balance {
            warmth: 0.2,
            tint: -0.1,
        };
        for (matrix, capture_setup, gamma_balance, density, expected) in [
            (
                camera,
                CaptureSetup::CameraWhite { temperature: 2700 },
                balance,
                probe,
                [
                    0.16859636363163494,
                    0.08681555928003697,
                    0.07072917134366734,
                ],
            ),
            (
                camera,
                CaptureSetup::default(),
                balance,
                probe,
                [0.1925537546964658, 0.09076704213427629, 0.07802054110290513],
            ),
            (
                camera,
                CaptureSetup::CameraWhite { temperature: 11000 },
                balance,
                probe,
                [0.20176697890276835, 0.093201361046068, 0.079353904479762],
            ),
            (
                camera,
                CaptureSetup::CameraRgb {},
                balance,
                probe,
                [0.0922545875540422, 0.07015777081258995, 0.06762924098233883],
            ),
            // Mixed dense reading: every tangent is limited (initial norm
            // 1.66). Reference uses complex-step derivatives of the forward
            // sensor polynomial and solves at the limited tangent points.
            (
                DMat3::IDENTITY,
                CaptureSetup::default(),
                Balance::default(),
                DVec3::new(1.7, 0.04, 1.6),
                [2902.8073186666957, 70.20261522069524, 2103.7054907928687],
            ),
            // Only the negative green record clips. The AP1 result itself
            // remains signed and substantially above unity.
            (
                DMat3::IDENTITY,
                CaptureSetup::CameraRgb {},
                Balance {
                    warmth: 0.4,
                    tint: -0.4,
                },
                DVec3::new(0., 0., 0.8),
                [-0.07520589160406192, -0.4069669708483367, 6.32080295589146],
            ),
        ] {
            let interpretation = NegativeInput {
                calibration: Calibration { dmin: DVec3::ONE },
                characteristic: Characteristic {
                    gamma: 0.68,
                    toe: 3.875,
                    shoulder: 0.02,
                },
                kind: NegativeKind::Colour {
                    capture_setup,
                    gamma_balance,
                },
            };
            let light = density
                .map(|d| 10_f64.powf(-d))
                .as_vec3()
                .extend(0.)
                .to_array();
            let source = ProcessingSource::new_continuous(&device, &[light], matrix, None).unwrap();
            let input = AuthoredPhotograph::new(
                &device.limits(),
                interpretation,
                FilmBaseline::default(),
                GradingSnapshot::new(vec![]).unwrap(),
                matrix,
                [0, 0, 1, 1].into(),
            )
            .unwrap();
            let pixel = read(&device, &queue, &kernel, &source, &input, 1)[0];
            assert_eq!(pixel[3], 0.);
            for c in 0..3 {
                assert!(
                    (f64::from(pixel[c]) - expected[c]).abs() <= 2e-6 + 2e-5 * expected[c].abs(),
                    "{interpretation:?} GPU={pixel:?} expected={expected:?}"
                );
            }
        }
    });
}

#[test]
fn silver_response_preserves_the_base_step_and_speed_point_and_stays_finite_at_zero_light() {
    let interpretation = NegativeInput {
        calibration: Calibration { dmin: DVec3::ONE },
        characteristic: Characteristic {
            gamma: 0.65,
            toe: 2.5,
            shoulder: 0.02,
        },
        kind: NegativeKind::BlackAndWhite,
    };
    pollster::block_on(async {
        let instance = antitone::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        let speed_point = 10_f32.powf(-0.10);
        // One ULP below the summed reference, before taking the transmission ratio.
        let just_below = 3_f32.next_down();
        let pixels = [
            [0.; 4],
            [speed_point, speed_point, speed_point, 0.],
            [1., 1., 1., 0.],
            [1., 1., just_below - 2., 0.],
        ];
        let source =
            ProcessingSource::new_continuous(&device, &pixels, DMat3::IDENTITY, None).unwrap();
        let grade = AuthoredPhotograph::new(
            &device.limits(),
            interpretation,
            FilmBaseline::default(),
            GradingSnapshot::new(vec![]).unwrap(),
            DMat3::IDENTITY,
            [0, 0, pixels.len() as u32, 1].into(),
        )
        .unwrap();
        let samples = read(&device, &queue, &kernel, &source, &grade, pixels.len());
        assert_eq!(samples[2], [0.; 4]);
        let density = (3. / f64::from(just_below)).log10();
        let q = 2.5 * std::f64::consts::LN_10 * density / (0.65 - 0.02 * density);
        let expected = q.exp_m1().powf(1. / 2.5) / divisor(0.65, 2.5, 0.02);
        for value in &samples[3][..3] {
            assert!((f64::from(*value) / expected - 1.).abs() < 2e-5);
        }
        assert_eq!(samples[1][3], 0.);
        for value in &samples[1][..3] {
            assert!((f64::from(*value) - SILVER_SPEED_LIGHT).abs() < 1e-7);
        }
        let actual = samples[0];
        assert_eq!(actual[3], 0.);
        assert!(actual[..3].iter().all(|v| v.is_finite() && *v > 65536.));
        assert!(actual[..3].iter().all(|v| *v == actual[0]));
    });
}

#[test]
fn gpu_strong_shoulder_reaches_the_transmission_tangent_before_its_pole() {
    pollster::block_on(async {
        let adapter = antitone::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        let gamma = 0.1;
        let toe = 2.5;
        let shoulder = 0.02;
        let h = shoulder / std::f64::consts::LN_10;
        let divisor = divisor(gamma, toe, shoulder);
        let join_exponent = (65536. * divisor).powf(toe).ln_1p();
        let join_density = gamma / (toe / join_exponent + h);
        let join = (-join_density).exp();
        let at_pole = (-gamma / h).exp();
        let samples = [join * 1.01, join, join * 0.99, at_pole, at_pole / 2., 0.];
        let interpretation = NegativeInput {
            calibration: Calibration { dmin: DVec3::ONE },
            characteristic: Characteristic {
                gamma,
                toe,
                shoulder,
            },
            kind: NegativeKind::BlackAndWhite,
        };
        let pixels = samples.map(|sample| {
            let light = sample as f32;
            [light, light, light, 0.]
        });
        let source =
            ProcessingSource::new_continuous(&device, &pixels, DMat3::IDENTITY, None).unwrap();
        let grade = AuthoredPhotograph::new(
            &device.limits(),
            interpretation,
            FilmBaseline::default(),
            GradingSnapshot::new(vec![]).unwrap(),
            DMat3::IDENTITY,
            [0, 0, samples.len() as u32, 1].into(),
        )
        .unwrap();
        let join_slope =
            65536. * gamma / ((gamma - h * join_density).powi(2) * (1. - (-join_exponent).exp()));
        let pixels = read(&device, &queue, &kernel, &source, &grade, samples.len());
        for (sample, pixel) in samples.into_iter().zip(pixels) {
            let expected = if sample <= join {
                65536. + join_slope * (1. - sample / join)
            } else {
                let density = -sample.ln();
                let q = toe * density / (gamma - h * density);
                q.exp_m1().powf(1. / toe) / divisor
            };
            assert_eq!(pixel[3], 0.);
            for actual in &pixel[..3] {
                assert!(
                    (f64::from(*actual) / expected - 1.).abs() < 2e-5,
                    "sample={sample}: {actual} != {expected}"
                );
            }
        }
    });
}

#[test]
fn analytic_highlight_tail_and_camera_unit_scaling_reach_the_gpu_unchanged() {
    pollster::block_on(async {
        let adapter = antitone::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        let divisor = divisor(1., 1., 0.);
        let join = 1. / (1. + divisor * 65536.);
        let samples = [1., 0.01, 0.005, join * 1.01, join * 0.99, join * 0.5, 0.];
        for scale in [1e-30, 1e-6, 1., 32.] {
            let interpretation = NegativeInput {
                calibration: Calibration {
                    dmin: DVec3::splat(scale),
                },
                characteristic: Characteristic {
                    gamma: 1.,
                    toe: 1.,
                    shoulder: 0.,
                },
                kind: NegativeKind::BlackAndWhite,
            };
            let pixels: Vec<_> = samples
                .iter()
                .map(|sample| {
                    let value = (sample * scale) as f32;
                    [value, value, value, 0.]
                })
                .collect();
            let source =
                ProcessingSource::new_continuous(&device, &pixels, DMat3::IDENTITY, None).unwrap();
            let grade = AuthoredPhotograph::new(
                &device.limits(),
                interpretation,
                FilmBaseline::default(),
                GradingSnapshot::new(vec![]).unwrap(),
                DMat3::IDENTITY,
                [0, 0, samples.len() as u32, 1].into(),
            )
            .unwrap();
            let actual = read(&device, &queue, &kernel, &source, &grade, samples.len());
            for (sample, pixel) in samples.into_iter().zip(actual) {
                let expected = if sample <= join {
                    65536. + (65536. + 1. / divisor) * (1. - sample / join)
                } else {
                    (1. / sample - 1.) / divisor
                };
                assert_eq!(pixel[3], 0.);
                for value in &pixel[..3] {
                    assert!(
                        value.is_finite()
                            && (f64::from(*value) - expected).abs() < 2e-5 * expected.abs().max(1.),
                        "scale={scale} sample={sample}: {value} != {expected}"
                    );
                }
            }
        }
    });
}

#[test]
fn gpu_references_need_representable_arithmetic_not_a_decoder_precision_floor() {
    for base in [1e-40, 1e-100] {
        let cal = Calibration {
            dmin: DVec3::splat(base),
        };
        for interpretation in [
            NegativeInput::from(cal),
            NegativeInput::black_and_white(cal),
        ] {
            let scalar = InputPipeline::new(interpretation, DMat3::IDENTITY).unwrap();
            assert!(scalar.apply(cal.dmin * 0.1).unwrap().rgb.is_finite());
            assert!(InputTransform::new(interpretation, DMat3::IDENTITY).is_err());
        }
    }
}

#[test]
fn shoulder_settings_prepare_without_a_source_precision_domain() {
    let interpretation = NegativeInput {
        calibration: Calibration { dmin: DVec3::ONE },
        characteristic: Characteristic {
            gamma: 0.1,
            toe: 2.5,
            shoulder: 0.02,
        },
        kind: NegativeKind::default(),
    };
    InputTransform::new(interpretation, DMat3::IDENTITY).unwrap();
}
