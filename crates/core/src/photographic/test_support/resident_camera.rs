use super::block_readback;
use crate::adjustment_layers::AdjustmentLayer;
use crate::adjustment_layers::AdjustmentLayerCoverage;

use crate::geometry::SourcePoint;
use crate::geometry::SourceRegion;
use crate::grade::GradeSettings;
use crate::grade::GradingSnapshot;
use crate::photographic::camera::ProcessingSource;
use crate::photographic::camera::SourceGeometry;
use crate::photographic::graph::authoring::PhotographTaps;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::processing::BaselineTransform;
use crate::processing::Calibration;
use crate::processing::FilmBaseline;
use crate::processing::InputPipeline;
use crate::processing::InputSettings;
use glam::DVec3;
use std::sync::Arc;

#[test]
fn packed_and_continuous_camera_cells_share_conversion_grade_and_repair_boundaries() {
    use crate::repair::{Repair, RepairId, RepairMask, RepairOrigin};
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let context = renderer.evaluation();
    context.set_retention_limit(0);
    let size = [13, 11];
    let matrix = crate::photographic::graph::test_support::matrix();
    for region in [
        SourceRegion::from([23, 37, 13, 11]),
        SourceRegion::from([23, 37, 31, 25]),
    ] {
        let geometry =
            SourceGeometry::new([region.x, region.y, region.width, region.height], size).unwrap();
        let native = geometry.size() == [region.width, region.height];
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [region.x, region.y, region.width, region.height],
                [2, 2],
                vec![
                    DVec3::new(1.2, 0.9, 1.1),
                    DVec3::new(0.95, 1.1, 0.85),
                    DVec3::new(1.1, 1.3, 0.95),
                    DVec3::new(0.9, 1.05, 1.2),
                ],
            )
            .unwrap(),
        );
        let gpu_field = Arc::new(GpuFlatField::new(&device, field.clone()).unwrap());
        let mut local = AdjustmentLayer::global(GradeSettings {
            exposure: 1.5,
            contrast: crate::grade::ContrastSettings {
                amount: 1.1,
                ..Default::default()
            },
            ..Default::default()
        });
        local.mask = AdjustmentLayerCoverage::Radial {
            center: SourcePoint([
                f64::from(region.x) + 0.6 * f64::from(region.width),
                f64::from(region.y) + 0.55 * f64::from(region.height),
            ]),
            radii: [3.2, 4.1],
            angle: 0.37,
            feather: 0.4,
        };
        let stack = GradingSnapshot::new(vec![
            AdjustmentLayer::global(GradeSettings {
                saturation: crate::grade::SaturationSettings {
                    amount: 0.8,
                    ..Default::default()
                },
                ..Default::default()
            }),
            local,
        ])
        .unwrap();
        let scalar_stack = stack.clone();
        let roll = FilmBaseline {
            exposure: 0.15,
            ..Default::default()
        };
        let scalar_roll = BaselineTransform::new(roll);
        let repaired = native.then(|| {
            let repair = Repair {
                id: RepairId(1),
                origin: RepairOrigin::Manual,
                mask: RepairMask::new([region.x + 4, region.y + 4], [3, 3], vec![true; 9]).unwrap(),
                offset: [16, 0],
            };
            Arc::new(
                // Donor support belongs to the captured source, beyond this processing tile.
                crate::repair::evaluate(
                    &repair,
                    [
                        region.x - 8,
                        region.y - 8,
                        region.width + 32,
                        region.height + 32,
                    ]
                    .into(),
                    |_| Ok([-0.3, 1.8, 0.5]),
                )
                .unwrap(),
            )
        });
        for continuous in [false, true] {
            let integer: Vec<[u16; 4]> = (0..size[0] * size[1])
                .map(|i| {
                    // Bright red and green with very little blue give signed
                    // AP1 in both interpretations: the Digital matrix subtracts
                    // red from blue, while the dense blue film record drives
                    // green negative. Keep the probe outside the repair.
                    if i == 0 {
                        return [65535, 65535, 16, 0];
                    }
                    let base = [0u16, 1200, 10000, 30000, 60000][i as usize % 5];
                    [
                        base,
                        (u32::from(base) * 3 / 4) as u16,
                        (u32::from(base) / 2 + 700) as u16,
                        0,
                    ]
                })
                .collect();
            let values: Vec<[f32; 4]> = integer
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    [
                        p[0] as f32
                            + if continuous {
                                0.375 + (i % 3) as f32 * 20000.
                            } else {
                                0.
                            },
                        p[1] as f32,
                        p[2] as f32,
                        0.,
                    ]
                    .map(|v| v / 65535.)
                })
                .collect();
            let source = if continuous {
                ProcessingSource::new_continuous(&device, &values, matrix, Some(geometry)).unwrap()
            } else {
                ProcessingSource::new(&device, &integer, matrix, Some(geometry)).unwrap()
            };
            for settings in [
                InputSettings::Digital {},
                InputSettings::negative(Calibration {
                    dmin: DVec3::splat(0.7),
                }),
            ] {
                let pipeline = Arc::new(
                    AuthoredPhotograph::new(
                        &device.limits(),
                        &settings,
                        roll,
                        stack.clone(),
                        matrix,
                        region,
                    )
                    .unwrap(),
                );
                let scalar_input = InputPipeline::new(&settings, matrix).unwrap();
                let mut input = AuthoredPhotograph::from(pipeline.clone())
                    .with_flat_field(Some(gpu_field.clone()));
                if let Some(repaired) = &repaired {
                    input.replacements =
                        crate::photographic::stages::healing::fixtures::replacements(
                            std::slice::from_ref(repaired),
                        )
                        .unwrap();
                }
                let raster = crate::photographic::raster::Raster::region(region, size);
                let photo = PhotographTaps::from_resident_fixture(&source, &input, raster).unwrap();
                let mut expected = vec![Vec::new(); 4];
                let mut nearest_effect = 0_f64;
                let mut correction_effect = 0_f64;
                let mut grade_effect = 0_f64;
                let mut repair_effect = 0_f64;
                let mut signed_hdr = [false; 2];
                for (i, value) in values.iter().enumerate() {
                    let x = i as u32 % size[0];
                    let y = i as u32 / size[0];
                    let point = [
                        region.x
                            + ((2 * u64::from(x) + 1) * u64::from(region.width)
                                / (2 * u64::from(size[0]))) as u32,
                        region.y
                            + ((2 * u64::from(y) + 1) * u64::from(region.height)
                                / (2 * u64::from(size[1]))) as u32,
                    ];
                    let position = SourcePoint(point.map(|v| f64::from(v) + 0.5));
                    let raw = DVec3::new(value[0] as f64, value[1] as f64, value[2] as f64);
                    let base = scalar_input
                        .apply(raw * field.gain(position.0).unwrap())
                        .unwrap();
                    correction_effect = correction_effect.max(
                        (base.rgb - scalar_input.apply(raw).unwrap().rgb)
                            .abs()
                            .max_element(),
                    );
                    let neutral = repaired.as_ref().map_or(base.rgb, |repair| {
                        DVec3::from_array(
                            repair
                                .pixel(point, base.rgb.to_array().map(|v| v as f32))
                                .map(f64::from),
                        )
                    });
                    repair_effect = repair_effect.max((neutral - base.rgb).abs().max_element());
                    signed_hdr[0] |= neutral.min_element() < 0.;
                    signed_hdr[1] |= neutral.max_element() > 1.;
                    let roll_rgb = scalar_roll.apply(neutral).unwrap();
                    let complete = scalar_stack.apply_rgb(roll_rgb, position).unwrap();
                    let affine = SourcePoint([
                        f64::from(region.x)
                            + (f64::from(x) + 0.5) * f64::from(region.width) / f64::from(size[0]),
                        f64::from(region.y)
                            + (f64::from(y) + 0.5) * f64::from(region.height) / f64::from(size[1]),
                    ]);
                    nearest_effect = nearest_effect.max(
                        (complete - scalar_stack.apply_rgb(roll_rgb, affine).unwrap())
                            .abs()
                            .max_element(),
                    );
                    grade_effect = grade_effect.max((complete - roll_rgb).abs().max_element());
                    for (dst, rgb) in expected
                        .iter_mut()
                        .zip([base.rgb, neutral, roll_rgb, complete])
                    {
                        dst.push([rgb.x, rgb.y, rgb.z, 0.]);
                    }
                }
                assert!(correction_effect > 0.01 && grade_effect > 0.01);
                assert_eq!(
                    signed_hdr,
                    [true, true],
                    "each resident fixture must exercise signed/HDR AP1"
                );
                if native {
                    assert!(repair_effect > 0.01);
                } else {
                    assert!(
                        nearest_effect > 1e-3,
                        "proxy fixture must distinguish nearest original centres from continuous footprint centres"
                    );
                }
                for (root, expected) in [
                    photo.unrepaired,
                    photo.neutral,
                    photo.baseline,
                    photo.graded,
                ]
                .into_iter()
                .zip(expected)
                {
                    let bounds = root.domain().finite().unwrap();
                    for tile in [size, [5, 4]] {
                        let actual =
                            block_readback::read(context, &queue, root.clone(), bounds, tile);
                        assert_eq!(actual.len(), expected.len());
                        for (actual, expected) in actual.iter().zip(&expected) {
                            assert_eq!(actual[3] as f64, expected[3]);
                            for c in 0..3 {
                                assert!(
                                    (actual[c] as f64 - expected[c]).abs()
                                        < 2e-5
                                            + 2e-5
                                                * expected[..3]
                                                    .iter()
                                                    .copied()
                                                    .map(f64::abs)
                                                    .fold(0., f64::max),
                                    "{settings:?} continuous={continuous} native={native}: {actual:?} vs {expected:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "isolated resident camera allocator comparison; excludes ImageValue preparation"]
fn resident_camera_execution_resources() {
    use std::sync::atomic::{AtomicU64, Ordering};
    crate::cache_observation::with_monitor(|monitor, device, queue| {
        let side = 1536;
        let region = SourceRegion::from([17, 29, side, side]);
        let renderer =
            pollster::block_on(crate::render_fixture::RenderFixture::new(device, queue)).unwrap();
        let matrix = crate::photographic::graph::test_support::matrix();
        let values: Vec<_> = (0..side * side)
            .map(|i| {
                let x = (i % side) as f32 / side as f32;
                let y = (i / side) as f32 / side as f32;
                [
                    0.15 + x,
                    0.2 + y * 0.5,
                    0.7 - x * 0.2,
                    0.,
                ]
            })
            .collect();
        let geometry = SourceGeometry::new([region.x, region.y, side, side], [side; 2]).unwrap();
        let source = ProcessingSource::new_continuous(device, &values, matrix, Some(geometry))
            .unwrap();
        drop(values);

        let pipeline = Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                FilmBaseline {
                    exposure: 0.3,
                    ..Default::default()
                },
                GradingSnapshot::new(vec![AdjustmentLayer::global(
                    GradeSettings { contrast: crate::grade::ContrastSettings { amount: 1.1, ..Default::default() }, saturation: crate::grade::SaturationSettings { amount: 0.9, ..Default::default() }, ..Default::default() },
                )])
                .unwrap(),
                matrix,
                region,
            )
            .unwrap(),
        );
        let film = crate::photographic::stages::grain::GrainPreset::ThirtyFiveMm.settings();
        let effects = crate::photographic::graph::authoring::Assembly::emulation(
            film, Default::default(), [side; 2], 17,
        ).unwrap();
        let input = AuthoredPhotograph::from(pipeline.clone()).with_definition(effects);
        let raster = crate::photographic::graph::resident::raster(&source, [side; 2]);
        let gate = queue.clone();
        let peak = Arc::new(AtomicU64::new(0));
        let observed = peak.clone();
        let gpu = device.clone();
        let _encoded_resources_observation = gate.observe_encoded_resources(move || {
            observed.fetch_max(
                crate::sys::allocated_resource_bytes(&gpu).unwrap() as u64,
                Ordering::Relaxed,
            );
        });
        let outputs = [false, true].map(|_| {
            crate::photographic::raster::buffer(device, [side; 2], "resident comparison output").unwrap()
        });
        for iteration in 0..6 {
            let order = if iteration % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            };
            for common in order {
                let output = outputs[usize::from(common)].clone();
                peak.store(0, Ordering::Relaxed);
                monitor.check()?;
                let started = std::time::Instant::now();
                let mut encoder = device.create_command_encoder(&Default::default());
                let (prepared, measured) = crate::evaluation::diagnostics::record(|| {
                    if common {
                        let root = PhotographTaps::from_resident_fixture(
                            &source, &input, raster,
                        ).unwrap().processed;
                        let prepared = crate::rendering::recorded_image::Prepared::from_composition(
                            device, raster, root, renderer.evaluation.clone(),
                        ).unwrap();
                        prepared.encode_from(device, &mut encoder, &source.input, &output).unwrap();
                        prepared
                    } else {
                        let prepared = crate::rendering::recorded_image::Prepared::with_context(
                            device,
                            &input.definition(),
                            raster,
                            renderer.evaluation.clone(),
                        ).unwrap();
                        let grade = crate::photographic::graph::test_support::CameraFixture::with_context(
                            renderer.evaluation.clone(),
                        );
                        grade.encode_grade(device, &mut encoder, &source, &output, &pipeline)
                            .unwrap();
                        prepared.encode_from(device, &mut encoder, &output, &output).unwrap();
                        prepared
                    }
                });
                let submission = queue.submit([encoder.finish()]);
                device
                    .poll(wgpu::PollType::Wait {
                        submission_index: Some(submission),
                        timeout: Some(std::time::Duration::from_secs(10)),
                    })
                    .map_err(|e| e.to_string())?;
                drop(prepared);
                let allocations = measured.buffer_allocations();
                println!(
                    "resident_resource common={common} iteration={iteration} adapter=authored_fixture seconds={:.9} retained_device={} encoded_device_peak={} evaluation_buffer_creations={} evaluation_buffer_bytes={}",
                    started.elapsed().as_secs_f64(),
                    crate::sys::allocated_resource_bytes(device).unwrap(),
                    peak.load(Ordering::Relaxed),
                    allocations.count,
                    allocations.bytes,
                );
            }
        }
        let captures = outputs
            .each_ref()
            .map(|output| crate::evaluation_gpu::read_rgba32f(device, queue, output));
        assert_eq!(
            captures[0], captures[1],
            "whole-request evaluation agrees with separately materialized photographic/effect boundaries"
        );
        drop((captures, outputs, source, input, pipeline, renderer));
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .map_err(|e| e.to_string())?;
        println!(
            "resident_resource retired_device={}",
            crate::sys::allocated_resource_bytes(device).unwrap()
        );
        monitor.check()?;
        Ok(())
    }).unwrap();
}

#[test]
fn cropped_resident_codes_keep_full_stride_and_integer_nearest_centre_correction() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let context = renderer.evaluation();
    context.set_retention_limit(0);
    let area: SourceRegion = [16_000_000, 15_000_000, 6001, 4003].into();
    let size = [7, 5];
    let geometry = SourceGeometry::new([area.x, area.y, area.width, area.height], size).unwrap();
    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![
                DVec3::new(1., 1.25, 0.75),
                DVec3::new(2., 1.25, 0.75),
                DVec3::new(1., 1.75, 1.),
                DVec3::new(2., 1.75, 1.),
            ],
        )
        .unwrap(),
    );
    let gpu_field = Arc::new(GpuFlatField::new(&device, field).unwrap());
    let codes: Vec<[u16; 4]> = (0..35)
        .map(|i| [10000 + i * 1300, 2000 + i * 500, 40000 - i * 700, 0])
        .collect();
    for continuous in [false, true] {
        let values: Vec<[f32; 4]> = codes
            .iter()
            .map(|p| {
                [
                    f32::from(p[0]) + if continuous { 50000.375 } else { 0. },
                    f32::from(p[1]),
                    f32::from(p[2]),
                    0.,
                ]
                .map(|v| v / 65535.)
            })
            .collect();
        let source = if continuous {
            ProcessingSource::new_continuous(
                &device,
                &values,
                glam::DMat3::IDENTITY,
                Some(geometry),
            )
            .unwrap()
        } else {
            ProcessingSource::new(&device, &codes, glam::DMat3::IDENTITY, Some(geometry)).unwrap()
        };
        let input = AuthoredPhotograph::new(
            &device.limits(),
            InputSettings::Digital {},
            FilmBaseline::default(),
            GradingSnapshot::new(vec![]).unwrap(),
            glam::DMat3::IDENTITY,
            area,
        )
        .unwrap();
        let input = input.with_flat_field(Some(gpu_field.clone()));
        let photo = PhotographTaps::from_resident_fixture(
            &source,
            &input,
            crate::photographic::raster::Raster::region(area, size),
        )
        .unwrap();
        let region: SourceRegion = [2, 1, 3, 3].into();
        for tile in [[3, 3], [2, 1]] {
            let actual = block_readback::read(
                context,
                &queue,
                photo.unrepaired.clone(),
                crate::geometry::cell_region(region).unwrap(),
                tile,
            );
            assert_eq!(actual.len(), 9);
            for (i, pixel) in actual.iter().enumerate() {
                let x = region.x + i as u32 % 3;
                let y = region.y + i as u32 / 3;
                let px = ((2 * x + 1) * area.width / (2 * size[0])) as f64 + 0.5;
                let py = ((2 * y + 1) * area.height / (2 * size[1])) as f64 + 0.5;
                let gain = [
                    1. + px / f64::from(area.width),
                    1.25 + 0.5 * py / f64::from(area.height),
                    0.75 + 0.25 * py / f64::from(area.height),
                ];
                let original = values[(y * size[0] + x) as usize];
                for channel in 0..3 {
                    let expected = f64::from(original[channel]) * gain[channel];
                    assert!(
                        (f64::from(pixel[channel]) - expected).abs() < 3e-6,
                        "continuous={continuous} pixel={i} channel={channel}: {pixel:?} expected={expected}"
                    );
                }
                assert_eq!(pixel[3], 0.);
            }
        }
    }
}
