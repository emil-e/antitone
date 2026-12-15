#![cfg(feature = "gpu")]
use crate::photographic::camera::ProcessingSource;
use crate::photographic::camera::SourceGeometry;
use crate::photographic::graph::test_support::CameraFixture;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::reference;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::test_inputs::AuthoredPhotograph;
use antitone::adjustment_layers::AdjustmentLayer;
use antitone::adjustment_layers::AdjustmentLayerCoverage;
use antitone::color::AP1_TO_XYZ;
use antitone::color::BRADFORD;
use antitone::color::Balance;
use antitone::flat_field::FlatField;
use antitone::geometry::SourcePoint;
use antitone::geometry::SourceRaster;
use antitone::geometry::SourceRegion;
use antitone::grade::GradeSettings;
use antitone::grade::GradingSnapshot;
use antitone::processing::Calibration;
use antitone::processing::DEFAULT_GAMMA;
use antitone::processing::FilmBaseline;
use antitone::processing::InputSettings;
use antitone::processing::Pipeline;
use antitone::processing::Response;
use glam::{DMat3, DVec2, DVec3};
use std::sync::Arc;

fn context() -> (wgpu::Device, crate::gpu::submission::Queue, CameraFixture) {
    pollster::block_on(async {
        let instance = antitone::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        (device, queue, kernel)
    })
}

fn calibration() -> Calibration {
    Calibration {
        dmin: DVec3::new(0.19, 0.14, 0.12),
    }
}

fn matrix() -> DMat3 {
    DMat3::from_cols(
        DVec3::new(0.6062, 0.0161, -0.0031),
        DVec3::new(0.3802, 1.1927, -0.1490),
        DVec3::new(0.0136, -0.2088, 1.1521),
    )
}

fn adjustment(mask: AdjustmentLayerCoverage, photo: GradeSettings) -> AdjustmentLayer {
    AdjustmentLayer {
        mask,
        grade: photo,
        enabled: true,
        invert: false,
        strength: 1.,
    }
}

fn codes(point: [u32; 2]) -> [u16; 4] {
    match (point[0] + point[1]) % 9 {
        0 => [0; 4],
        1 => [65535, 0, 65535, 42],
        2 => [65535; 4],
        3 => [12452, 9175, 7864, 65535],
        // Dense green stays below base in every channel and drives blue negative
        // through the camera matrix, independently of above-base clipping.
        4 => [8000, 256, 5000, 123],
        _ => [
            point[0].wrapping_mul(1871) as u16,
            point[1].wrapping_mul(7919) as u16,
            (point[0] + point[1]).wrapping_mul(3413) as u16,
            123,
        ],
    }
}

fn pixels(raster: SourceRaster) -> Vec<[u16; 4]> {
    let [width, height] = raster.size();
    (0..width * height)
        .map(|i| codes(raster.source_pixel([i % width, i / width]).unwrap()))
        .collect()
}

fn source(
    device: &wgpu::Device,
    area: SourceRegion,
    size: [u32; 2],
    matrix: DMat3,
) -> (ProcessingSource, Vec<[u16; 4]>) {
    let pixels = pixels(SourceRaster::new(area, size).unwrap());
    let source = ProcessingSource::new(
        device,
        &pixels,
        matrix,
        Some(SourceGeometry::new([area.x, area.y, area.width, area.height], size).unwrap()),
    )
    .unwrap();
    assert_eq!(source.byte_len(), pixels.len() as u64 * 8);
    (source, pixels)
}

#[allow(clippy::too_many_arguments)]
fn read(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    kernel: &CameraFixture,
    source: &ProcessingSource,
    n: usize,
    grade: &AuthoredPhotograph,
    legacy: Option<ProcessingParameters>,
) -> Vec<[f32; 4]> {
    let size = n as u64 * 16;
    assert_eq!(size, source.byte_len() * 2);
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
    if let Some(parameters) = legacy {
        kernel.encode(device, &mut encoder, source, &output, parameters);
    } else {
        kernel
            .encode_grade(device, &mut encoder, source, &output, grade)
            .unwrap();
    }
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

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    let u = t.min(1. - t);
    let v = u * u * (3. - 2. * u);
    if t <= 0.5 { v } else { 1. - v }
}

fn coverage(mask: AdjustmentLayerCoverage, point: [f64; 2]) -> f64 {
    let point = DVec2::from_array(point);
    match mask {
        AdjustmentLayerCoverage::Global {} => 1.,
        AdjustmentLayerCoverage::Linear { start, end } => {
            let start = DVec2::from_array(start.0);
            let delta = DVec2::from_array(end.0) - start;
            let length = delta.x.hypot(delta.y);
            smooth(((point - start) / length).dot(delta / length))
        }
        AdjustmentLayerCoverage::Radial {
            center,
            radii,
            angle,
            feather,
        } => {
            let delta = point - DVec2::from_array(center.0);
            let (sin, cos) = angle.sin_cos();
            let radius = ((cos * delta.x + sin * delta.y) / radii[0])
                .hypot((-sin * delta.x + cos * delta.y) / radii[1]);
            if radius >= 1. {
                0.
            } else if radius <= 1. - feather {
                1.
            } else {
                smooth((1. - radius) / feather)
            }
        }
    }
}

fn local_reference(mut rgb: DVec3, layers: &[AdjustmentLayer], point: [f64; 2]) -> DVec3 {
    for a in layers {
        if !a.enabled || a.strength == 0. {
            continue;
        }
        let m = coverage(a.mask, point);
        let w = a.strength * if a.invert { 1. - m } else { m };
        if w == 0. {
            continue;
        }
        rgb *= (w * a.grade.exposure).exp2();
        if a.grade.wb != Balance::default() {
            let warmth = w * a.grade.wb.warmth / 2_f64.sqrt();
            let tint = w * a.grade.wb.tint / 6_f64.sqrt();
            let gains = DVec3::new(warmth + tint, -2. * tint, -warmth + tint).exp();
            let cones = BRADFORD * AP1_TO_XYZ;
            rgb = (cones.inverse() * DMat3::from_diagonal(gains) * cones) * rgb;
        }
        let c = 1. + w * (a.grade.tone.contrast - 1.);
        rgb = reference::contrast_mix(rgb, c, a.grade.tone.pivot, a.grade.tone.preserve_colour)
            .unwrap();
        let s = 1. + w * (a.grade.saturation.amount - 1.);
        rgb = reference::saturation(rgb, s, w * a.grade.saturation.vibrance).unwrap();
    }
    rgb
}

fn assert_reference(
    actual: &[[f32; 4]],
    pixels: &[[u16; 4]],
    raster: SourceRaster,
    snapshot: &GradingSnapshot,
    global: Pipeline,
    field: Option<&FlatField>,
) {
    let mut signed = false;
    let mut hdr = false;
    for (i, pixel) in pixels.iter().enumerate() {
        let xy = raster
            .source_pixel([i as u32 % raster.size()[0], i as u32 / raster.size()[0]])
            .unwrap();
        let point = [xy[0] as f64 + 0.5, xy[1] as f64 + 0.5];
        let scan = DVec3::new(pixel[0] as f64, pixel[1] as f64, pixel[2] as f64) / 65535.;
        let scan = scan
            * field
                .map(|field| field.gain(point).unwrap())
                .unwrap_or(DVec3::ONE);
        let inverted = global.apply(scan).unwrap();
        let expected = local_reference(inverted.rgb, snapshot.layers(), point);
        assert_eq!(actual[i][3], 0.);
        signed |= inverted.rgb.min_element() < 0. || expected.min_element() < 0.;
        hdr |= inverted.rgb.max_element() > 1.;
        // Signed matrix products can cancel in one channel; this checks the model at the RGB scale.
        let allowed = 2e-5 + 2e-4 * expected.abs().max_element();
        for c in 0..3 {
            assert!(
                actual[i][c].is_finite() && (actual[i][c] as f64 - expected[c]).abs() <= allowed,
                "pixel={i} point={point:?} channel={c} GPU={:?} reference={expected:?} layers={:?}",
                actual[i],
                snapshot.layers()
            );
        }
    }
    assert!(
        signed && hdr,
        "fixture must exercise signed/HDR working data"
    );
}

#[test]
fn analytic_linear_radial_and_ordered_weighted_controls_match_independent_reference() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([120, 80, 128, 96]);
    let size = [16, 12];
    let field = Arc::new(
        FlatField::from_nodes(
            [120, 80, 128, 96],
            [2, 2],
            vec![
                DVec3::new(0.81, 1.17, 0.97),
                DVec3::new(1.23, 0.78, 1.07),
                DVec3::new(1.11, 0.99, 0.89),
                DVec3::new(0.93, 1.03, 1.14),
            ],
        )
        .unwrap(),
    );
    let gpu_field = Arc::new(GpuFlatField::new(&device, field.clone()).unwrap());
    for corrected in [false, true] {
        let (source, pixels) = source(&device, area, size, matrix());
        for case in 0..18 {
            let mask = if case % 2 == 0 {
                AdjustmentLayerCoverage::Linear {
                    start: SourcePoint([140.5, 90.5]),
                    end: SourcePoint([180.5, 130.5]),
                }
            } else {
                AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([184.5, 124.5]),
                    radii: [60., 32.],
                    angle: [0., 0.371, std::f64::consts::FRAC_PI_2][case / 2 % 3],
                    feather: [0., 0.5, 1.][case / 6 % 3],
                }
            };
            let photo = GradeSettings {
                exposure: [0.713456, -1.7, 2.31][case % 3],
                wb: Balance {
                    warmth: [-1., 0., 1.][case / 3 % 3],
                    tint: [1., -0.123456789, -1.][case % 3],
                },
                tone: antitone::grade::ToneSettings {
                    contrast: [0.4, 0.71234567, 1.6][case / 2 % 3],
                    pivot: [0.01, 0.18, 1.][case / 6 % 3],
                    preserve_colour: [0., 0.432156, 1.][case % 3],
                    ..Default::default()
                },
                saturation: antitone::grade::SaturationSettings {
                    amount: [0., 0.71234567, 2.][case % 3],
                    vibrance: [-1., 0.21345678, 1.][case / 3 % 3],
                },
            };
            let mut local = adjustment(mask, photo);
            local.invert = case % 4 == 0;
            local.strength = [1., 0.73, 0.31][case / 3 % 3];
            let mut layers = vec![local];
            if case >= 12 {
                let mut second = adjustment(
                    AdjustmentLayerCoverage::Linear {
                        start: SourcePoint([210.5, 84.5]),
                        end: SourcePoint([160.5, 150.5]),
                    },
                    GradeSettings {
                        exposure: -0.7,
                        tone: antitone::grade::ToneSettings {
                            contrast: 1.6,
                            ..Default::default()
                        },
                        saturation: antitone::grade::SaturationSettings {
                            amount: 1.3,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
                second.strength = 0.61;
                layers.push(second);
                if case % 2 == 0 {
                    layers.reverse();
                }
            }
            let snapshot = GradingSnapshot::new(
                std::iter::once(antitone::adjustment_layers::AdjustmentLayer::global(
                    GradeSettings {
                        tone: antitone::grade::ToneSettings {
                            contrast: 1.21,
                            ..Default::default()
                        },
                        saturation: antitone::grade::SaturationSettings {
                            amount: 1.2,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                ))
                .chain(layers)
                .collect(),
            )
            .unwrap();
            let grade = AuthoredPhotograph::new(
                &device.limits(),
                calibration(),
                FilmBaseline::default(),
                snapshot.clone(),
                matrix(),
                area,
            )
            .unwrap();
            assert_eq!(grade.snapshot(), &snapshot);
            let grade = grade.with_flat_field(corrected.then(|| gpu_field.clone()));
            let actual = read(
                &device,
                &queue,
                &kernel,
                &source,
                pixels.len(),
                &grade,
                None,
            );
            assert_reference(
                &actual,
                &pixels,
                SourceRaster::new(area, size).unwrap(),
                &snapshot,
                Pipeline::new(calibration(), FilmBaseline::default(), matrix()).unwrap(),
                corrected.then_some(field.as_ref()),
            );
        }
    }
}

#[test]
fn roll_and_photo_wb_precede_local_grading_at_the_current_default_gamma() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([120, 80, 27, 24]);
    let size = [11, 9];
    let roll = FilmBaseline {
        wb: Balance {
            warmth: 0.23,
            tint: -0.17,
        },
        ..FilmBaseline::default()
    };
    let snapshot = GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings {
            wb: Balance {
                warmth: -0.11,
                tint: 0.07,
            },
            tone: antitone::grade::ToneSettings {
                contrast: 1.03,
                ..Default::default()
            },
            ..Default::default()
        }),
        adjustment(
            AdjustmentLayerCoverage::Linear {
                start: SourcePoint([125., 83.]),
                end: SourcePoint([141., 99.]),
            },
            GradeSettings {
                exposure: 0.3,
                wb: Balance {
                    warmth: 0.13,
                    tint: 0.09,
                },
                tone: antitone::grade::ToneSettings {
                    contrast: 1.02,
                    ..Default::default()
                },
                saturation: antitone::grade::SaturationSettings {
                    amount: 1.1,
                    ..Default::default()
                },
            },
        ),
    ])
    .unwrap();
    let grade = AuthoredPhotograph::new(
        &device.limits(),
        calibration(),
        roll,
        snapshot.clone(),
        matrix(),
        area,
    )
    .unwrap();
    let (source, pixels) = source(&device, area, size, matrix());
    let actual = read(
        &device,
        &queue,
        &kernel,
        &source,
        pixels.len(),
        &grade,
        None,
    );
    assert_reference(
        &actual,
        &pixels,
        SourceRaster::new(area, size).unwrap(),
        &snapshot,
        Pipeline::new(calibration(), roll, matrix()).unwrap(),
        None,
    );
}

#[test]
fn tightened_global_local_bounds_admit_photographic_stacks_with_independent_pixel_agreement() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([12, 12, 8192, 5472]);
    let size = [31, 19];
    for (gamma, global, count) in [0.60, 0.65].into_iter().flat_map(|gamma| {
        [
            (gamma, GradeSettings::default(), 3),
            (
                gamma,
                GradeSettings {
                    exposure: -2.,
                    tone: antitone::grade::ToneSettings {
                        contrast: 1.05,
                        ..Default::default()
                    },
                    saturation: antitone::grade::SaturationSettings {
                        amount: 1.2,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                if gamma == 0.60 { 3 } else { 4 },
            ),
        ]
    }) {
        let input = InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative {
                dmin: Some(calibration().dmin),
                response: Response::film(),
                gamma,
                gamma_balance: Balance::default(),
            },
            noise_reduction: Default::default(),
            flat_field: None,
            baseline: Default::default(),
            scan_orientation: Default::default(),
        };
        let roll = FilmBaseline::default();
        let layers: Vec<_> = (0..count)
            .map(|i| AdjustmentLayer {
                mask: if i % 2 == 1 {
                    AdjustmentLayerCoverage::Radial {
                        center: SourcePoint([4100., 2750.]),
                        radii: [3500., 2300.],
                        angle: 0.3,
                        feather: 0.8,
                    }
                } else {
                    AdjustmentLayerCoverage::Linear {
                        start: SourcePoint([900., 800.]),
                        end: SourcePoint([7000., 4400.]),
                    }
                },
                grade: GradeSettings {
                    exposure: 0.25,
                    wb: Balance {
                        warmth: 0.005,
                        tint: -0.003,
                    },
                    tone: antitone::grade::ToneSettings {
                        contrast: 1.01,
                        preserve_colour: 0.25,
                        ..Default::default()
                    },
                    saturation: antitone::grade::SaturationSettings {
                        amount: 1.02,
                        vibrance: 0.4,
                    },
                },
                enabled: true,
                invert: i % 3 == 0,
                strength: 0.6,
            })
            .collect();
        let snapshot = GradingSnapshot::new(
            std::iter::once(antitone::adjustment_layers::AdjustmentLayer::global(global))
                .chain(layers)
                .collect(),
        )
        .unwrap();
        for matrix in [DMat3::IDENTITY, matrix()] {
            let grade = AuthoredPhotograph::new(
                &device.limits(),
                &input,
                roll,
                snapshot.clone(),
                matrix,
                area,
            )
            .unwrap_or_else(|error| {
                panic!("gamma={gamma} global={global:?} count={count} matrix={matrix:?}: {error}")
            });
            let (source, pixels) = source(&device, area, size, matrix);
            let actual = read(
                &device,
                &queue,
                &kernel,
                &source,
                pixels.len(),
                &grade,
                None,
            );
            assert_reference(
                &actual,
                &pixels,
                SourceRaster::new(area, size).unwrap(),
                &snapshot,
                Pipeline::new(&input, roll, matrix).unwrap(),
                None,
            );
        }
    }
}

#[test]
fn default_response_ordered_locals_preserve_corrected_noisy_shadows() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([120, 80, 32, 8]);
    let raster = SourceRaster::new(area, [32, 8]).unwrap();
    let field = Arc::new(
        FlatField::from_nodes(
            [120, 80, 32, 8],
            [2, 2],
            vec![
                DVec3::new(0.81, 1.17, 0.97),
                DVec3::new(1.23, 0.78, 1.07),
                DVec3::new(1.11, 0.99, 0.89),
                DVec3::new(0.93, 1.03, 1.14),
            ],
        )
        .unwrap(),
    );
    let pixels: Vec<_> = (0..256)
        .map(|i| match i % 4 {
            0 => [0, 1, 0, 0],
            1 => [900, 300, 100, 0],
            2 => {
                let noise = (i % 7) as i32 - 3;
                [
                    (12452 + noise) as u16,
                    (9175 - noise) as u16,
                    (7864 + 2 * noise) as u16,
                    0,
                ]
            }
            _ => codes([i % 32, i / 32]),
        })
        .collect();
    let roll = FilmBaseline::default();
    assert_eq!(DEFAULT_GAMMA, antitone::processing::DEFAULT_GAMMA);
    for corrected in [false, true] {
        let cal = if corrected {
            (calibration()).validate().unwrap()
        } else {
            calibration()
        };
        let source = ProcessingSource::new(
            &device,
            &pixels,
            matrix(),
            Some(SourceGeometry::new([120, 80, 32, 8], [32, 8]).unwrap()),
        )
        .unwrap();
        let gpu_field =
            corrected.then(|| Arc::new(GpuFlatField::new(&device, field.clone()).unwrap()));
        let mut layers = vec![
            adjustment(
                AdjustmentLayerCoverage::Linear {
                    start: SourcePoint([121., 80.]),
                    end: SourcePoint([149., 87.]),
                },
                GradeSettings {
                    exposure: 0.5,
                    wb: Balance {
                        warmth: 0.02,
                        tint: -0.01,
                    },
                    ..Default::default()
                },
            ),
            adjustment(
                AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([135., 84.]),
                    radii: [14., 5.],
                    angle: 0.3,
                    feather: 0.8,
                },
                GradeSettings {
                    exposure: -0.25,
                    tone: antitone::grade::ToneSettings {
                        contrast: 1.05,
                        ..Default::default()
                    },
                    saturation: antitone::grade::SaturationSettings {
                        amount: 1.1,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ),
        ];
        let mut results = Vec::new();
        for _ in 0..2 {
            let snapshot = GradingSnapshot::new(
                std::iter::once(antitone::adjustment_layers::AdjustmentLayer::global(
                    GradeSettings::default(),
                ))
                .chain(layers.clone())
                .collect(),
            )
            .unwrap();
            let grade =
                AuthoredPhotograph::new(&device.limits(), cal, roll, snapshot, matrix(), area)
                    .unwrap();
            let grade = grade.with_flat_field(gpu_field.clone());
            let actual = read(
                &device,
                &queue,
                &kernel,
                &source,
                pixels.len(),
                &grade,
                None,
            );
            let global = Pipeline::new(cal, roll, matrix()).unwrap();
            let mut signed = false;
            let mut hdr = false;
            for (i, pixel) in pixels.iter().enumerate() {
                let xy = raster.source_pixel([i as u32 % 32, i as u32 / 32]).unwrap();
                let point = [xy[0] as f64 + 0.5, xy[1] as f64 + 0.5];
                let scan = DVec3::new(pixel[0] as f64, pixel[1] as f64, pixel[2] as f64) / 65535.;
                let scan = scan
                    * if corrected {
                        field.gain(point).unwrap()
                    } else {
                        DVec3::ONE
                    };
                let inverted = global.apply(scan).unwrap();
                let expected = local_reference(inverted.rgb, &layers, point);
                assert_eq!(actual[i][3], 0.);
                signed |= expected.min_element() < 0.;
                hdr |= expected.max_element() > 1.;
                for c in 0..3 {
                    assert!(
                        actual[i][c].is_finite()
                            && (actual[i][c] as f64 - expected[c]).abs()
                                <= 2e-5 + 2e-4 * expected[c].abs(),
                        "corrected={corrected} point={point:?} channel={c} GPU={:?} reference={expected:?}",
                        actual[i]
                    );
                }
            }
            assert!(signed && hdr);
            results.push(actual);
            layers.reverse();
        }
        assert!(
            results[0].iter().zip(&results[1]).any(|(a, b)| a != b),
            "the ordered fixture must distinguish nonlinear processing order"
        );
    }
}

#[test]
fn local_bypasses_preserve_bits_and_only_active_masks_require_geometry() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([0, 0, 8, 8]);
    let pixels = pixels(SourceRaster::new(area, [8, 8]).unwrap());
    let source = ProcessingSource::new(&device, &pixels, matrix(), None).unwrap();
    let global = GradeSettings {
        tone: antitone::grade::ToneSettings {
            contrast: 0.71,
            ..Default::default()
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 1.8,
            ..Default::default()
        },
        ..Default::default()
    };
    let empty = GradingSnapshot::new(vec![antitone::adjustment_layers::AdjustmentLayer::global(
        global,
    )])
    .unwrap();
    let prepared = AuthoredPhotograph::new(
        &device.limits(),
        calibration(),
        FilmBaseline::default(),
        empty.clone(),
        matrix(),
        area,
    )
    .unwrap();

    let baseline = read(
        &device,
        &queue,
        &kernel,
        &source,
        pixels.len(),
        &prepared,
        None,
    );
    assert_reference(
        &baseline,
        &pixels,
        SourceRaster::new(area, [8, 8]).unwrap(),
        &empty,
        Pipeline::new(calibration(), FilmBaseline::default(), matrix()).unwrap(),
        None,
    );
    let bits = |pixels: &[[f32; 4]]| {
        pixels
            .iter()
            .map(|p| p.map(f32::to_bits))
            .collect::<Vec<_>>()
    };

    let mask = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([100., 0.]),
        end: SourcePoint([200., 0.]),
    };
    for mode in 0..4 {
        let mut a = adjustment(
            mask,
            GradeSettings {
                exposure: 3.,
                ..Default::default()
            },
        );
        match mode {
            0 => a.enabled = false,
            1 => a.strength = 0.,
            2 => {
                a.grade = GradeSettings {
                    tone: antitone::grade::ToneSettings {
                        pivot: 1.,
                        preserve_colour: 1.,
                        ..Default::default()
                    },
                    ..Default::default()
                }
            }
            _ => {}
        }
        let snapshot = GradingSnapshot::new(vec![
            antitone::adjustment_layers::AdjustmentLayer::global(global),
            a,
        ])
        .unwrap();
        let prepared = AuthoredPhotograph::new(
            &device.limits(),
            calibration(),
            FilmBaseline::default(),
            snapshot,
            matrix(),
            area,
        )
        .unwrap();
        let mut source = ProcessingSource::new(&device, &pixels, matrix(), None).unwrap();
        if mode == 3 {
            let output = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: pixels.len() as u64 * 16,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            assert!(
                kernel
                    .encode_grade(&device, &mut encoder, &source, &output, &prepared)
                    .is_err()
            );
            source = ProcessingSource::new(
                &device,
                &pixels,
                matrix(),
                Some(SourceGeometry::new([0, 0, 8, 8], [8, 8]).unwrap()),
            )
            .unwrap();
        }
        let actual = read(
            &device,
            &queue,
            &kernel,
            &source,
            pixels.len(),
            &prepared,
            None,
        );
        assert_eq!(bits(&actual), bits(&baseline));
    }
}

#[test]
fn source_centres_at_nonzero_origins_preserve_fractional_mask_geometry() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([8000, 6000, 128, 96]);
    let size = [8, 6];
    let point = [f64::from(area.x) + 8.5, f64::from(area.y) + 8.5];
    let (source, pixels) = source(&device, area, size, matrix());
    for mask in [
        AdjustmentLayerCoverage::Linear {
            start: SourcePoint([point[0] - 0.25, point[1]]),
            end: SourcePoint([point[0] + 0.25, point[1]]),
        },
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([point[0] - 0.125, point[1]]),
            radii: [0.25, 0.5],
            angle: 0.71345,
            feather: 1.,
        },
    ] {
        let snapshot = GradingSnapshot::new(vec![
            antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings::default()),
            adjustment(
                mask,
                GradeSettings {
                    exposure: 1.,
                    ..Default::default()
                },
            ),
        ])
        .unwrap();
        let grade = AuthoredPhotograph::new(
            &device.limits(),
            calibration(),
            FilmBaseline::default(),
            snapshot.clone(),
            matrix(),
            area,
        )
        .unwrap();
        let actual = read(
            &device,
            &queue,
            &kernel,
            &source,
            pixels.len(),
            &grade,
            None,
        );
        assert_reference(
            &actual,
            &pixels,
            SourceRaster::new(area, size).unwrap(),
            &snapshot,
            Pipeline::new(calibration(), FilmBaseline::default(), matrix()).unwrap(),
            None,
        );
    }
}

#[test]
fn proxy_and_padded_tiles_agree_with_same_full_source_pixels() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([120, 80, 27, 24]);
    let snapshot = GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings {
            exposure: 0.7,
            tone: antitone::grade::ToneSettings {
                contrast: 1.13,
                ..Default::default()
            },
            ..Default::default()
        }),
        adjustment(
            AdjustmentLayerCoverage::Linear {
                start: SourcePoint([120.5, 90.5]),
                end: SourcePoint([140.5, 100.5]),
            },
            GradeSettings {
                exposure: 1.2,
                wb: Balance {
                    warmth: 0.31,
                    tint: -0.67,
                },
                tone: antitone::grade::ToneSettings {
                    contrast: 0.41,
                    ..Default::default()
                },
                saturation: antitone::grade::SaturationSettings {
                    amount: 1.73,
                    ..Default::default()
                },
            },
        ),
        adjustment(
            AdjustmentLayerCoverage::Radial {
                center: SourcePoint([135.5, 90.5]),
                radii: [16., 12.],
                angle: 0.713,
                feather: 0.73,
            },
            GradeSettings {
                tone: antitone::grade::ToneSettings {
                    contrast: 1.41,
                    ..Default::default()
                },
                saturation: antitone::grade::SaturationSettings {
                    amount: 0.31,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
    ])
    .unwrap();
    let grade = AuthoredPhotograph::new(
        &device.limits(),
        calibration(),
        FilmBaseline::default(),
        snapshot.clone(),
        matrix(),
        area,
    )
    .unwrap();
    let (full, full_pixels) = source(&device, area, [27, 24], matrix());
    let full_output = read(
        &device,
        &queue,
        &kernel,
        &full,
        full_pixels.len(),
        &grade,
        None,
    );
    for (region, size) in [
        (area, [7, 5]),
        (SourceRegion::from([120, 80, 10, 24]), [10, 24]),
        (SourceRegion::from([130, 80, 10, 24]), [10, 24]),
        (SourceRegion::from([140, 80, 10, 24]), [10, 24]),
    ] {
        let raster = SourceRaster::new(region, size).unwrap();
        let (source, pixels) = source(&device, region, size, matrix());
        let output = read(
            &device,
            &queue,
            &kernel,
            &source,
            pixels.len(),
            &grade,
            None,
        );
        for (i, pixel) in output.iter().enumerate() {
            let xy = raster
                .source_pixel([i as u32 % size[0], i as u32 / size[0]])
                .unwrap();
            if xy[0] < area.x + area.width {
                let index = ((xy[1] - area.y) * area.width + xy[0] - area.x) as usize;
                assert_eq!(
                    pixel.map(f32::to_bits),
                    full_output[index].map(f32::to_bits)
                );
            }
        }
    }
}

#[test]
fn full_and_fractional_weights_apply_exposure_contrast_and_saturation() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([0, 0, 8, 8]);
    let mask = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([0., 0.]),
        end: SourcePoint([1., 0.]),
    };
    let input = InputSettings::Film {
        interpretation: crate::processing::FilmInterpretation::Negative {
            dmin: Some(calibration().dmin),
            response: Response::film(),
            gamma: 0.65,
            gamma_balance: Balance::default(),
        },
        noise_reduction: Default::default(),
        flat_field: None,
        baseline: Default::default(),
        scan_orientation: Default::default(),
    };
    let roll = FilmBaseline::default();
    let camera_matrix = matrix();
    let (source, pixels) = source(&device, area, [8, 8], camera_matrix);
    let empty = GradingSnapshot::new(vec![]).unwrap();
    let upstream = AuthoredPhotograph::new(
        &device.limits(),
        &input,
        roll,
        empty.clone(),
        camera_matrix,
        area,
    )
    .unwrap();
    let baseline = read(
        &device,
        &queue,
        &kernel,
        &source,
        pixels.len(),
        &upstream,
        None,
    );
    let raster = SourceRaster::new(area, [8, 8]).unwrap();
    assert_reference(
        &baseline,
        &pixels,
        raster,
        &empty,
        Pipeline::new(&input, roll, camera_matrix).unwrap(),
        None,
    );
    for exposure in [-2., 0., 2.] {
        for contrast in [0.4, 1., 1.6] {
            let photo = GradeSettings {
                exposure,
                tone: antitone::grade::ToneSettings {
                    contrast,
                    pivot: 0.03,
                    preserve_colour: 1.,
                    ..Default::default()
                },
                saturation: antitone::grade::SaturationSettings {
                    amount: 1.73,
                    vibrance: 0.43,
                },
                ..Default::default()
            };
            let snapshot = GradingSnapshot::new(vec![
                antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings::default()),
                adjustment(mask, photo),
            ])
            .unwrap();
            let prepared = AuthoredPhotograph::new(
                &device.limits(),
                &input,
                roll,
                snapshot.clone(),
                camera_matrix,
                area,
            )
            .unwrap();
            let actual = read(
                &device,
                &queue,
                &kernel,
                &source,
                pixels.len(),
                &prepared,
                None,
            );
            // Film-base inversion rounding is amplified by nonlinear grading.
            // Check inversion independently above, then grade its actual f32 samples.
            for (i, (actual, baseline)) in actual.iter().zip(&baseline).enumerate() {
                let point = raster
                    .source_pixel([i as u32 % 8, i as u32 / 8])
                    .unwrap()
                    .map(|v| f64::from(v) + 0.5);
                let rgb = DVec3::new(baseline[0] as f64, baseline[1] as f64, baseline[2] as f64);
                let expected = local_reference(rgb, snapshot.layers(), point);
                let allowed = 2e-5 + 2e-4 * expected.abs().max_element();
                assert_eq!(actual[3], baseline[3]);
                for c in 0..3 {
                    assert!(
                        actual[c].is_finite() && (actual[c] as f64 - expected[c]).abs() <= allowed,
                        "pixel={i} {photo:?}: {actual:?} vs {expected:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn ordered_attenuation_and_amplification_restore_the_input() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([0, 0, 8, 8]);
    let (source, pixels) = source(&device, area, [8, 8], matrix());
    let mask = AdjustmentLayerCoverage::Linear {
        start: SourcePoint([-2., 0.]),
        end: SourcePoint([-1., 0.]),
    };
    let snapshot = GradingSnapshot::new(
        std::iter::once(antitone::adjustment_layers::AdjustmentLayer::global(
            GradeSettings::default(),
        ))
        .chain(
            [-2., -2., 2., 2.]
                .map(|exposure| {
                    adjustment(
                        mask,
                        GradeSettings {
                            exposure,
                            ..Default::default()
                        },
                    )
                })
                .to_vec(),
        )
        .collect(),
    )
    .unwrap();
    let grade = AuthoredPhotograph::new(
        &device.limits(),
        calibration(),
        FilmBaseline::default(),
        snapshot,
        matrix(),
        area,
    )
    .unwrap();
    let identity = AuthoredPhotograph::new(
        &device.limits(),
        calibration(),
        FilmBaseline::default(),
        GradingSnapshot::new(vec![antitone::adjustment_layers::AdjustmentLayer::global(
            GradeSettings::default(),
        )])
        .unwrap(),
        matrix(),
        area,
    )
    .unwrap();
    let expected = read(
        &device,
        &queue,
        &kernel,
        &source,
        pixels.len(),
        &identity,
        None,
    );
    let actual = read(
        &device,
        &queue,
        &kernel,
        &source,
        pixels.len(),
        &grade,
        None,
    );
    for (a, b) in actual.iter().zip(expected) {
        for c in 0..3 {
            assert!((a[c] - b[c]).abs() <= 1e-5 * b[c].abs().max(1.));
        }
        assert_eq!(a[3], b[3]);
    }
}

#[test]
fn unrepresentable_masks_are_no_ops_even_when_inverted() {
    let (device, queue, kernel) = context();
    let area = SourceRegion::from([0, 0, 8, 8]);
    let (camera, pixels) = source(&device, area, [8, 8], matrix());
    let exposure = GradeSettings {
        exposure: 1.,
        ..Default::default()
    };
    let global = AdjustmentLayer::global(exposure);
    let extreme = [
        AdjustmentLayerCoverage::Radial {
            center: SourcePoint([0.5, 0.5]),
            radii: [f64::MIN_POSITIVE, 1.],
            angle: 0.,
            feather: 0.5,
        },
        AdjustmentLayerCoverage::Linear {
            start: SourcePoint([0., 0.]),
            end: SourcePoint([f64::MIN_POSITIVE, 0.]),
        },
    ];
    let render = |layers| {
        let grade = AuthoredPhotograph::new(
            &device.limits(),
            calibration(),
            FilmBaseline::default(),
            GradingSnapshot::new(layers).unwrap(),
            matrix(),
            area,
        )
        .unwrap();
        read(
            &device,
            &queue,
            &kernel,
            &camera,
            pixels.len(),
            &grade,
            None,
        )
    };
    let ungraded = render(vec![]);
    let expected = render(vec![global]);
    assert_ne!(expected, ungraded, "the usable layer must change the image");
    for mask in extreme {
        for invert in [false, true] {
            let omitted = AdjustmentLayer {
                invert,
                ..adjustment(mask, exposure)
            };
            assert_eq!(render(vec![omitted]), ungraded);
            assert_eq!(render(vec![omitted, global]), expected);
        }
    }
}

#[test]
fn extreme_stacks_render_but_mismatched_camera_basis_rejects() {
    let (device, _queue, kernel) = context();
    let area = SourceRegion::from([0, 0, 8, 8]);
    let active = adjustment(
        AdjustmentLayerCoverage::Linear {
            start: SourcePoint([0., 0.]),
            end: SourcePoint([8., 0.]),
        },
        GradeSettings {
            exposure: 16.,
            tone: antitone::grade::ToneSettings {
                contrast: 1.6,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let (deep_source, deep_pixels) = source(&device, area, [8, 8], matrix());
    for preserve in [0., 0.5, 1.] {
        let layer = AdjustmentLayer {
            grade: GradeSettings {
                tone: antitone::grade::ToneSettings {
                    preserve_colour: preserve,
                    ..active.grade.tone
                },
                ..active.grade
            },
            ..active
        };
        let stack = GradingSnapshot::new(vec![layer; 16]).unwrap();
        let deep_grade = AuthoredPhotograph::new(
            &device.limits(),
            calibration(),
            FilmBaseline::default(),
            stack,
            matrix(),
            area,
        )
        .unwrap();
        let actual = read(
            &device,
            &_queue,
            &kernel,
            &deep_source,
            deep_pixels.len(),
            &deep_grade,
            None,
        );
        assert!(actual.iter().flatten().all(|value| value.is_finite()));
        assert!(
            actual
                .iter()
                .any(|pixel| pixel[..3].iter().any(|value| *value > 1.))
        );
        assert!(
            actual
                .iter()
                .any(|pixel| pixel[..3].iter().any(|value| *value < 0.))
        );
        assert!(
            actual
                .iter()
                .any(|pixel| pixel[0] != pixel[1] || pixel[1] != pixel[2]),
            "the extreme fixture must exercise preservation, not only its neutral bypass"
        );
    }

    let grade = AuthoredPhotograph::new(
        &device.limits(),
        calibration(),
        FilmBaseline::default(),
        GradingSnapshot::new(vec![
            antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings::default()),
            active,
        ])
        .unwrap(),
        matrix(),
        area,
    )
    .unwrap();
    let (source, pixels) = source(&device, area, [8, 8], DMat3::IDENTITY);
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: pixels.len() as u64 * 16,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    assert!(
        kernel
            .encode_grade(&device, &mut encoder, &source, &output, &grade)
            .is_err()
    );
}
