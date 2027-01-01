use crate::evaluation::*;
use crate::photographic::reference::oklab;
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    geometry::{SourcePoint, SourceRegion},
    grade::{ContrastSettings, GradeSettings, GradingSnapshot},
    photographic::stages::grading::Grading,
    processing::FilmBaseline,
};
use glam::DVec3;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use wgpu::util::DeviceExt;

mod dynamic_range;

#[test]
fn grading_stages_follow_branches_and_count_each_shared_definition_once() {
    let region = CellRegion::new([0, 0], [8, 4]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let base = borrowed_input(domain);
    let make = || {
        Grading::new(
            &wgpu::Limits::default(),
            FilmBaseline {
                exposure: 0.5,
                ..Default::default()
            },
            GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
                exposure: 0.75,
                ..Default::default()
            })])
            .unwrap(),
            [0, 0, 8, 4].into(),
        )
        .unwrap()
        .compose(base.clone())
        .unwrap()
    };
    let graded = make();
    let stages = Grading::stage_count(&graded);
    assert!(stages > 0);
    let halo = crate::photographic::stages::halation::HalationParameters {
        sigma: 0.25,
        strength: 0.54,
    }
    .compose(graded.clone())
    .unwrap();
    assert_eq!(
        Grading::stage_count(&halo),
        stages,
        "both halation branches reach the same grading definitions"
    );

    let independent = make();
    assert!(graded.same_definition(&independent));
    let combined = value::Value::new(
        graded.domain(), region,
        vec![graded.request(region).unwrap(), independent.request(region).unwrap()],
        value::Operation::new(
            "retained argument ownership witness", (),
            "fn pixel(cell:vec2i,position:vec2f,a:vec4f,b:vec4f)->vec4f{return vec4f((a.rgb+b.rgb)*0.5,a.w);}",
            "pixel", value::Access::Pointwise,
        ),
    ).unwrap();
    assert_eq!(
        Grading::stage_count(&combined),
        2 * stages,
        "equivalent but separately captured arguments still have separate owners"
    );
}

fn buffer(device: &wgpu::Device, values: &[[f32; 4]]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("captured neutral test samples"),
        contents: bytemuck::cast_slice(values),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
    })
}

fn record(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    renderer: &crate::render_fixture::RenderFixture,
    root: Value,
    region: CellRegion,
    input: &wgpu::Buffer,
) -> (Vec<[f32; 4]>, u64) {
    let context = renderer.evaluation();
    let domain = root.domain();
    let evaluation = context
        .request(
            root,
            Region {
                bounds: region,
                grid: domain.grid,
            },
            Tiling {
                tile: [region.width, region.height],
            },
        )
        .unwrap();
    let destination = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("requested photographic region"),
        size: u64::from(region.width) * u64::from(region.height) * 16,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let (encoder, metrics) = diagnostics::record(|| {
        let recorded = context
            .record(evaluation, context.materializations(), vec![])
            .unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        assert!(
            recorded
                .encode_into(device, &mut encoder, input, input)
                .is_err(),
            "a borrowed source cannot be repurposed as writable storage"
        );
        recorded
            .encode_into(device, &mut encoder, input, &destination)
            .unwrap();
        encoder
    });
    queue.submit([encoder.finish()]);
    (
        crate::evaluation_gpu::read_rgba32f(device, queue, &destination),
        metrics.encoded_work().compute_passes,
    )
}

#[test]
fn vibrance_changes_muted_colours_more_without_rotating_hue_or_reordering_chroma() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let mut pixels = vec![[-0.18, -0.18, -0.18, 0.], [4., 4., 4., 0.]];
    for hue in [0.7_f64, 3.5] {
        for chroma in [0.03, 0.12, 0.24] {
            let rgb = oklab::from_oklab(DVec3::new(0.6, chroma * hue.cos(), chroma * hue.sin()));
            pixels.push(rgb.as_vec3().extend(0.).to_array());
        }
    }
    let region = CellRegion::new([0, 0], [pixels.len() as u32, 1]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let input = buffer(&device, &pixels);
    let lab = |p: &[f32; 4]| oklab::to_oklab(DVec3::new(p[0].into(), p[1].into(), p[2].into()));
    for vibrance in [-1., 0., 1.] {
        let layer = AdjustmentLayer::global(GradeSettings {
            saturation: crate::grade::SaturationSettings {
                vibrance,
                ..Default::default()
            },
            ..Default::default()
        });
        let grade = Grading::new(
            &device.limits(),
            FilmBaseline::default(),
            GradingSnapshot::new(vec![layer]).unwrap(),
            crate::geometry::source_region(region).unwrap(),
        )
        .unwrap();
        let image = grade.compose(borrowed_input(domain)).unwrap();
        let actual = record(&device, &queue, &renderer, image, region, &input).0;
        assert_eq!(actual[..2], pixels[..2]);
        if vibrance == 0. {
            assert_eq!(actual, pixels);
            continue;
        }
        for (original, edited) in pixels[2..]
            .as_chunks::<3>()
            .0
            .iter()
            .zip(actual[2..].as_chunks::<3>().0)
        {
            let mut gains = Vec::new();
            let mut previous_chroma = 0.;
            for (p, q) in original.iter().zip(edited) {
                let (p, q) = (lab(p), lab(q));
                let (before, after) = (p.y.hypot(p.z), q.y.hypot(q.z));
                assert!((p.x - q.x).abs() < 2e-6, "lightness changed");
                // Compare unit hue vectors so a hue reversal cannot pass as collinearity.
                assert!((p.y / before - q.y / after).abs() < 2e-4);
                assert!((p.z / before - q.z / after).abs() < 2e-4);
                assert!(after > previous_chroma, "chroma order changed");
                previous_chroma = after;
                gains.push((after / before - 1.) * vibrance);
            }
            assert!(
                gains[0] > 0.1,
                "full Vibrance must materially change muted chroma"
            );
            assert!(
                gains[0] > gains[1] && gains[1] > gains[2] && gains[2] > 0.,
                "{gains:?}"
            );
        }
    }
}

#[cfg(all(feature = "project", feature = "ocio-reference"))]
#[test]
fn standalone_vibrance_precedes_film_paper_and_both_display_targets() {
    use crate::{
        colour_treatments::{LutChain, colour_film},
        ocio::CpuRenderer,
        rendering::OutputTarget,
    };
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let pixels = [
        [0.22, 0.18, 0.14, 7.],
        [0.18, 0.18, 0.18, 7.],
        [0.04, 0.15, 0.7, 7.],
        [1.2, 0.3, 0.02, 7.],
    ];
    let region = CellRegion::new([0, 0], [pixels.len() as u32, 1]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let input = buffer(&device, &pixels);
    let paper = Arc::new(
        colour_film::Model::new(
            colour_film::Selection {
                negative: None,
                paper: Default::default(),
            },
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap()
        .bake(65, &std::sync::atomic::AtomicBool::new(false))
        .unwrap(),
    );
    let mut baseline = None;
    for vibrance in [0., -1., 1.] {
        let grading = Grading::new(
            &device.limits(),
            FilmBaseline::default(),
            GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
                saturation: crate::grade::SaturationSettings {
                    vibrance,
                    ..Default::default()
                },
                ..Default::default()
            })])
            .unwrap(),
            [0, 0, pixels.len() as u32, 1].into(),
        )
        .unwrap();
        let graded = grading.compose(borrowed_input(domain)).unwrap();
        let (working, _) = record(&device, &queue, &renderer, graded.clone(), region, &input);
        if let Some(baseline) = &baseline {
            let baseline: &Vec<[f32; 4]> = baseline;
            assert!(
                (working[0][0] - baseline[0][0]).abs() > 0.01,
                "standalone Vibrance must change a muted colour"
            );
        } else {
            baseline = Some(working.clone());
        }
        for asset in [None, Some(paper.clone())] {
            let chain = LutChain {
                reproduction: asset.clone(),
                ..Default::default()
            };
            let treated: Vec<_> = working
                .iter()
                .map(|pixel| {
                    let rgb = DVec3::new(pixel[0] as f64, pixel[1] as f64, pixel[2] as f64);
                    asset
                        .as_ref()
                        .map_or(Ok(rgb), |asset| asset.lut().apply(rgb))
                        .unwrap()
                })
                .collect();
            for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                let scene = renderer.looks.apply(graded.clone(), &chain).unwrap();
                let displayed = renderer.drt.get(target).apply(scene).unwrap();
                let (actual, _) = record(&device, &queue, &renderer, displayed, region, &input);
                let expected = CpuRenderer::new(target).unwrap().render(&treated).unwrap();
                for (actual, expected) in actual.iter().zip(expected) {
                    for c in 0..3 {
                        assert!(
                            (actual[c] - expected[c]).abs() < 3e-4,
                            "v={vibrance}, paper={}, {target:?}: {actual:?} vs {expected:?}",
                            asset.is_some()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn feathered_contrast_scales_distance_from_grey_before_display() {
    use crate::rendering::OutputTarget;

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let grey = 0.18_f32;
    let bright = grey * 32.;
    let dark = grey / 32.;
    let pixels = [bright, bright, bright, grey, dark, 0.].map(|y| [y, y, y, 0.]);
    let region = CellRegion::new([0, 0], [pixels.len() as u32, 1]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let layer = AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([0.5, 0.5]),
            end: SourcePoint([2.5, 0.5]),
        },
        ..AdjustmentLayer::global(GradeSettings {
            contrast: crate::grade::ContrastSettings {
                amount: 0.6,
                ..Default::default()
            },
            ..Default::default()
        })
    };
    let graded = Grading::new(
        &device.limits(),
        FilmBaseline::default(),
        GradingSnapshot::new(vec![layer]).unwrap(),
        [0, 0, region.width, 1].into(),
    )
    .unwrap()
    .compose(borrowed_input(domain))
    .unwrap();
    let input = buffer(&device, &pixels);
    let (working, _) = record(&device, &queue, &renderer, graded.clone(), region, &input);

    // Half and full coverage scale the five-stop span by 0.8 and 0.6.
    // Encoded black starts at −16 stops and lifts into the log branch.
    let expected = [
        bright,
        grey * 16.,
        grey * 8.,
        grey,
        grey / 8.,
        (0.4 * grey.log2() - 0.6 * 16.).exp2(),
    ]
    .map(|y| [y, y, y, 0.]);
    for (actual, expected) in working.iter().zip(expected) {
        for c in 0..3 {
            assert!(
                (actual[c] - expected[c]).abs() < 2e-6,
                "{actual:?} vs {expected:?}"
            );
        }
    }

    let display = |image| renderer.drt.get(OutputTarget::Srgb).apply(image).unwrap();
    let expected_input = buffer(&device, &expected);
    let (expected, _) = record(
        &device,
        &queue,
        &renderer,
        display(borrowed_input(domain)),
        region,
        &expected_input,
    );
    let (actual, _) = record(&device, &queue, &renderer, display(graded), region, &input);
    for (actual, expected) in actual.iter().zip(expected) {
        for c in 0..3 {
            assert!(
                (actual[c] - expected[c]).abs() < 2e-5,
                "{actual:?} vs {expected:?}"
            );
        }
    }
    assert!(
        actual[0][0] - actual[2][0] > 0.01,
        "visible highlight adjustment"
    );
}

#[test]
fn toe_and_shoulder_follow_weighted_contrast_but_not_its_pivot() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let region = CellRegion::new([0, 0], [1, 1]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let render = |stops: [f32; 3], snapshot| {
        let values = stops.map(|s| 0.18 * s.exp2());
        let input = buffer(&device, &[[values[0], values[1], values[2], 7.]]);
        let graph = Grading::new(
            &device.limits(),
            FilmBaseline::default(),
            snapshot,
            [0, 0, 1, 1].into(),
        )
        .unwrap()
        .compose(borrowed_input(domain))
        .unwrap();
        let pixel = record(&device, &queue, &renderer, graph, region, &input).0[0];
        assert_eq!(pixel[3], 7.);
        DVec3::from_array([pixel[0], pixel[1], pixel[2]].map(|v| f64::from(v / 0.18).log2()))
    };

    // Half strength gives 1.5× contrast around +1 stop: −7/3, 1/3 and 3
    // land at −4, 0 and +4. The bends then move the outer channels independently.
    let layer = AdjustmentLayer {
        strength: 0.5,
        ..AdjustmentLayer::global(GradeSettings {
            contrast: ContrastSettings {
                amount: 2.,
                pivot: 0.36,
                toe: 1.,
                shoulder: -0.5,
                ..Default::default()
            },
            ..Default::default()
        })
    };
    let photo = GradingSnapshot::new(vec![layer]).unwrap();
    let actual = render([-7. / 3., 1. / 3., 3.], photo);
    assert!(
        (actual - DVec3::new(-3.2, 0., 3.6)).abs().max_element() < 1e-5,
        "{actual}"
    );

    // A bend alone must activate Project grading even with neutral Contrast.
    for (toe, shoulder, expected) in [
        (-0.25, 0., DVec3::new(-4.425, 0., 4.)),
        (0., 1., DVec3::new(-4., 0., 7.2)),
        (-1., 1., DVec3::new(-7.2, 0., 7.2)),
        (1., -1., DVec3::new(-2.4, 0., 2.4)),
        (-0.001, 0.001, DVec3::new(-4.0016, 0., 4.0016)),
    ] {
        let project = GradingSnapshot::new(vec![])
            .unwrap()
            .with_project_grade(GradeSettings {
                contrast: ContrastSettings {
                    toe,
                    shoulder,
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap();
        let actual = render([-4., 0., 4.], project);
        assert!((actual - expected).abs().max_element() < 1e-5, "{actual}");
    }

    // Half strength selects ±0.5 (one stop), not half of the full 3.2-stop shift.
    let expansion = AdjustmentLayer {
        strength: 0.5,
        ..AdjustmentLayer::global(GradeSettings {
            contrast: ContrastSettings {
                toe: -1.,
                shoulder: 1.,
                ..Default::default()
            },
            ..Default::default()
        })
    };
    let photo = GradingSnapshot::new(vec![expansion]).unwrap();
    let actual = render([-4., 0., 4.], photo);
    assert!(
        (actual - DVec3::new(-5., 0., 5.)).abs().max_element() < 1e-5,
        "{actual}"
    );

    // Neutral ramp from the Broad comparison: matching at four stops alone
    // cannot distinguish the chosen shape from a more concentrated bend.
    let broad = GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
        contrast: ContrastSettings {
            toe: 0.625,
            shoulder: -0.625,
            ..Default::default()
        },
        ..Default::default()
    })])
    .unwrap();
    let actual = render([-2., 1., 8.], broad);
    let expected = DVec3::new(-1.824417, 0.986183, 5.030450);
    assert!((actual - expected).abs().max_element() < 1e-5, "{actual}");
}

#[test]
fn preserve_restores_gpu_chroma_at_the_toned_lightness() {
    use crate::color::oklab::{AP1_TO_LMS, LIGHTNESS};

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let pixels = [[2.4, 1.2, -0.1, 0.]];
    let input = buffer(&device, &pixels);
    let region = CellRegion::new([0, 0], [1, 1]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let render = |amount, toe, shoulder, preserve| {
        let graded = Grading::new(
            &device.limits(),
            FilmBaseline::default(),
            GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
                contrast: crate::grade::ContrastSettings {
                    amount,
                    toe,
                    shoulder,
                    preserve_colour: preserve,
                    ..Default::default()
                },
                ..Default::default()
            })])
            .unwrap(),
            [0, 0, 1, 1].into(),
        )
        .unwrap()
        .compose(borrowed_input(domain))
        .unwrap();
        record(&device, &queue, &renderer, graded, region, &input).0[0]
    };
    let roots = |pixel: [f32; 4]| {
        (*AP1_TO_LMS * DVec3::new(pixel[0].into(), pixel[1].into(), pixel[2].into())).map(f64::cbrt)
    };
    let before = roots(pixels[0]);
    for (amount, toe, shoulder) in [(0.7, 0., 0.), (1., 0.4, -0.75), (1.2, 0.4, -1.)] {
        let toned = roots(render(amount, toe, shoulder, 0.));
        let preserved = roots(render(amount, toe, shoulder, 1.));
        assert!(
            LIGHTNESS.dot(before - toned) > 0.01,
            "Tone must darken this bright sample"
        );
        assert!(LIGHTNESS.dot(preserved - toned).abs() < 2e-6);
        // Equal differences in cube-root cone coordinates leave both opponents unchanged.
        let delta = preserved - before;
        assert!((delta.max_element() - delta.min_element()).abs() < 2e-6);
        assert!(
            (preserved - toned).abs().max_element() > 0.01,
            "Preserve changes chroma"
        );
    }
}

#[test]
fn photographic_grading_keeps_signed_hdr_and_saturates_only_extreme_arithmetic() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let pixels = [
        [1e35, 1e35, 1e35, 7.],
        [-1e35, -1e35, -1e35, 7.],
        [f32::MAX, -f32::MAX, f32::MAX, 7.],
        [1e37, -4.038491e36, 0., 7.],
        [-0.25, 0.5, 4., 7.],
    ];
    let area = SourceRegion::from([0, 0, pixels.len() as u32, 1]);
    let domain = Domain {
        bounds: Some(crate::geometry::cell_region(area).unwrap()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let input = buffer(&device, &pixels);
    for contrast in [0.4, 1., 2.] {
        for colour in [0., 0.5, 1.] {
            let layer = AdjustmentLayer::global(GradeSettings {
                exposure: 16.,
                contrast: crate::grade::ContrastSettings {
                    amount: contrast,
                    preserve_colour: colour,
                    ..Default::default()
                },
                saturation: crate::grade::SaturationSettings {
                    amount: 2.,
                    ..Default::default()
                },
                ..Default::default()
            });
            let grading = Grading::new(
                &device.limits(),
                FilmBaseline {
                    exposure: 16.,
                    ..Default::default()
                },
                GradingSnapshot::new(vec![layer]).unwrap(),
                area,
            )
            .unwrap();
            let root = grading.compose(borrowed_input(domain)).unwrap();
            let (actual, _) = record(
                &device,
                &queue,
                &renderer,
                root,
                domain.finite().unwrap(),
                &input,
            );
            assert_eq!(actual.len(), pixels.len());
            for pixel in &actual {
                assert!(
                    pixel[..3].iter().all(|value| value.is_finite()),
                    "contrast={contrast} colour={colour}: {pixel:?}"
                );
                assert_eq!(
                    pixel[3], 7.,
                    "arithmetic saturation preserves input metadata"
                );
            }
            assert!(
                actual[0][..3].iter().all(|value| *value > 1.),
                "extreme highlights must not turn black or be clipped to display white: contrast={contrast} colour={colour} actual={:?}",
                actual[0]
            );
            assert!(
                actual[1][..3].iter().all(|value| *value < 0.),
                "large signed working values must remain signed: contrast={contrast} colour={colour} actual={:?}",
                actual[1]
            );
        }
    }

    let pixels = [[-0.25, 0.5, 4000., 7.], [-1e20, 1e20, 0., 7.]];
    let area = SourceRegion::from([0, 0, 2, 1]);
    let domain = Domain {
        bounds: Some(crate::geometry::cell_region(area).unwrap()),
        ..domain
    };
    let input = buffer(&device, &pixels);
    let grading = Grading::new(
        &device.limits(),
        FilmBaseline {
            exposure: 1.,
            ..Default::default()
        },
        GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
            exposure: 1.,
            ..Default::default()
        })])
        .unwrap(),
        area,
    )
    .unwrap();
    let root = grading.compose(borrowed_input(domain)).unwrap();
    let (actual, _) = record(
        &device,
        &queue,
        &renderer,
        root,
        domain.finite().unwrap(),
        &input,
    );
    for (actual, original) in actual.iter().zip(pixels) {
        for channel in 0..3 {
            let expected = original[channel] * 4.;
            assert!(
                (actual[channel] - expected).abs() <= 2e-6 * expected.abs().max(1.),
                "two +1 EV grades must multiply ordinary signed/HDR samples by four"
            );
        }
        assert_eq!(actual[3], original[3]);
    }
}

#[test]
fn extreme_grading_stays_finite_through_actual_grain_generation_and_application() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let region = CellRegion::new([0, 0], [64, 64]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let grading = Grading::new(
        &device.limits(),
        FilmBaseline {
            exposure: 16.,
            ..Default::default()
        },
        GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
            exposure: 16.,
            ..Default::default()
        })])
        .unwrap(),
        crate::geometry::source_region(region).unwrap(),
    )
    .unwrap();
    let base = grading.compose(borrowed_input(domain)).unwrap();
    let model = crate::photographic::stages::grain::GrainParameters {
        grain_size: 3.,
        amplitude: 0.2,
        colour: 1.,
    };
    let root = model.compose(base, 17);
    let mut outputs = Vec::new();
    for value in [0.18, 1e35] {
        let input = buffer(&device, &vec![[value, value, value, 7.]; 64 * 64]);
        let (actual, _) = record(&device, &queue, &renderer, root.clone(), region, &input);
        assert!(
            actual
                .iter()
                .all(|pixel| pixel[..3].iter().all(|value| value.is_finite())),
            "grade and grain must compose without producing nonfinite pixels"
        );
        assert!(actual.iter().all(|pixel| pixel[3] == 7.));
        outputs.push(actual);
    }
    let ordinary = &outputs[0];
    let low = ordinary
        .iter()
        .map(|pixel| pixel[0])
        .fold(f32::INFINITY, f32::min);
    let high = ordinary
        .iter()
        .map(|pixel| pixel[0])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        high > low * 1.01,
        "the constant plate must acquire actual grain variation"
    );
    assert!(
        outputs[1]
            .iter()
            .all(|pixel| pixel[..3].iter().all(|value| *value > 1.)),
        "saturated highlights must stay positive HDR rather than becoming black"
    );
}

#[test]
fn overflowing_matrix_products_retry_without_turning_signed_channels_into_nan() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let pixels = [[f32::MAX, f32::MAX, 1., 7.], [1., 1., 1., 7.]];
    let domain = Domain {
        bounds: Some([0, 0, 2, 1].into()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let function = Function::new(
        format!(
            "{}\n{}",
            crate::photographic::stages::shader::functions(),
            r#"
fn matrix_retry_probe(pixel: vec4f, position: vec2f) -> vec4f {
    let columns = array<vec4f, 3>(
        vec4f(3.0, 3.0, -3.0, 0.0),
        vec4f(-3.0, 3.0, -3.0, 0.0),
        vec4f(0.0));
    let rgb = matrix_product(columns, array<f32, 3>(pixel.r, pixel.g, pixel.b));
    return vec4f(rgb[0], rgb[1], rgb[2], pixel.w);
}
"#
        ),
        "matrix_retry_probe",
    );
    let root = pointwise(borrowed_input(domain), function);
    let (actual, _) = record(
        &device,
        &queue,
        &renderer,
        root,
        domain.finite().unwrap(),
        &buffer(&device, &pixels),
    );
    assert_eq!(
        actual[0][0], 0.,
        "equal opposite matrix terms cancel before magnitude restoration"
    );
    assert!(actual[0][1].is_finite() && actual[0][1] > 1., "{actual:?}");
    assert!(actual[0][2].is_finite() && actual[0][2] < -1., "{actual:?}");
    assert_eq!(actual[0][3], 7.);
    assert_eq!(
        actual[1],
        [0., 6., -6., 7.],
        "ordinary matrix arithmetic is unchanged"
    );
}

#[test]
fn photographic_grading_can_be_captured_without_a_device() {
    let area = SourceRegion::from([11, 17, 8, 6]);
    let layer = AdjustmentLayer::global(GradeSettings {
        exposure: 0.5,
        ..Default::default()
    });
    let input = crate::photographic::test_inputs::AuthoredPhotograph::new(
        &wgpu::Limits::default(),
        crate::processing::InputSettings::Digital {},
        FilmBaseline::default(),
        GradingSnapshot::new(vec![layer]).unwrap(),
        glam::DMat3::IDENTITY,
        area,
    )
    .unwrap();
    let source = borrowed_input(Domain {
        bounds: Some(crate::geometry::cell_region(area).unwrap()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    });
    let grade = input.grade().unwrap().compose(source.clone()).unwrap();
    assert!(Grading::stage_count(&grade) > 0);
    let region = grade.domain().finite().unwrap();
    assert!(!grade.same_definition(&source));
    assert_eq!(grade.region_for(&source, region).unwrap(), Some(region));
}

#[test]
fn a_borrowed_source_can_deliver_a_whole_or_partial_region_without_processing() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let domain = Domain {
        bounds: Some([11, 17, 8, 5].into()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let pixels: Vec<_> = (0..40)
        .map(|i| [i as f32 * 0.1 - 0.4, i as f32, 1.5, 0.])
        .collect();
    let input = buffer(&device, &pixels);
    for region in [domain.finite().unwrap(), CellRegion::from([13, 18, 3, 2])] {
        let (actual, _) = record(
            &device,
            &queue,
            &renderer,
            borrowed_input(domain),
            region,
            &input,
        );
        let expected: Vec<_> = (region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| domain.finite().unwrap().index([x, y]))
            })
            .map(|i| pixels[i])
            .collect();
        assert_eq!(actual, expected);
    }
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, &input),
        pixels
    );
}

#[test]
fn gamma_pivot_holds_metered_grey_while_lower_and_higher_densities_shift_oppositely() {
    use crate::{
        color::{Balance, ap1_to_cones, opponent_coordinates},
        processing::{Calibration, CaptureSetup, NegativeInput, NegativeKind, gamma_pivot_wb},
    };
    use glam::DMat3;

    let from = NegativeInput {
        kind: NegativeKind::Colour {
            capture_setup: CaptureSetup::CameraRgb {},
            gamma_balance: Balance::default(),
        },
        ..NegativeInput::from(Calibration {
            dmin: DVec3::splat(0.8),
        })
    };

    // Default colour speed point: 0.15 OD at √2/S, grey metered at π·12.5/(4S).
    let metered = std::f64::consts::PI * 12.5 / (4. * std::f64::consts::SQRT_2);
    let grey = 0.6 / 2.5 * (1. + (10_f64.powf(0.15 * 2.5 / 0.6) - 1.) * metered.powf(2.5)).log10();
    // Identity camera, narrowband: the offline forward fit on the neutral APD axis.
    let linear = DVec3::new(0.8509582253994828, 0.9748540004779889, 1.0108430320115733);
    let curve = DVec3::new(
        0.01841403302808193,
        -0.006223667975284557,
        -0.0020208976313552673,
    );
    let pixels = [0.5, 1., 1.5].map(|scale| {
        let d = grey * scale;
        let measured = (linear + curve * d) * d;
        let scan = from.calibration.dmin * measured.map(|m| 10_f64.powf(-m));
        scan.as_vec3().extend(1.).to_array()
    });

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let region = CellRegion::new([0, 0], [3, 1]);
    let camera = borrowed_input(Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    });
    let input = buffer(&device, &pixels);
    let render = |negative, wb| {
        let positive = crate::photographic::graph::camera_response::positive(
            camera.clone(),
            negative,
            DMat3::IDENTITY,
        )
        .unwrap();
        let image = Grading::baseline_image(positive, FilmBaseline { wb, exposure: 0. }).unwrap();
        let (output, _) = record(&device, &queue, &renderer, image, region, &input);
        output
            .into_iter()
            .map(|[r, g, b, _]| DVec3::new(r.into(), g.into(), b.into()))
            .collect::<Vec<_>>()
    };
    let grey = render(from, Balance::default())[1];
    // The fitted record-to-AP1 matrix has a relative white residual of about 1e-5.
    assert!((grey - DVec3::splat(0.18)).abs().max_element() < 3e-6);
    let wb = Balance {
        warmth: 0.12,
        tint: -0.08,
    };
    let before = render(from, wb);
    let mut to = from;
    to.set_gamma_balance(Balance {
        warmth: 0.14,
        tint: -0.04,
    });
    for gamma in [0.6, 0.85] {
        to.characteristic.gamma = gamma;
        let next = gamma_pivot_wb(
            (from.characteristic, from.gamma_balance()),
            (to.characteristic, to.gamma_balance()),
            wb,
        )
        .unwrap();
        let after = render(to, next);
        let cones = ap1_to_cones();
        let shift =
            |i: usize| opponent_coordinates(((cones * after[i]) / (cones * before[i])).ln());
        assert!(shift(1).length() < 5e-6, "{:?}", shift(1));
        assert!(shift(0).x * shift(2).x < -0.001);
    }
}

#[test]
fn baseline_controls_render_at_endpoints_or_neutral() {
    use crate::{color::Balance, processing::BaselineTransform};

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let region = CellRegion::new([0, 0], [1, 1]);
    let root = borrowed_input(Domain {
        bounds: Some(region),
        grid: Grid {
            coverage: 1,
            ..Grid::axis_aligned([0.; 2], [1.; 2])
        },
    });
    let rgb = DVec3::new(0.125, 0.25, 0.5);
    let source = buffer(&device, &[[0.125, 0.25, 0.5, 1.]]);
    let render = |roll| {
        let image = Grading::baseline_image(root.clone(), roll).unwrap();
        record(&device, &queue, &renderer, image, region, &source).0[0]
    };
    let scalar = |roll| BaselineTransform::new(roll).apply(rgb).unwrap();
    let unchanged = render(FilmBaseline::default());
    assert_eq!(unchanged, [0.125, 0.25, 0.5, 1.]);

    let partial = FilmBaseline {
        wb: Balance {
            warmth: 0.,
            tint: 0.5,
        },
        exposure: 0.,
    };
    let expected_pixel = render(partial);
    assert_ne!(expected_pixel, unchanged, "the usable tint still applies");
    let expected_scalar = scalar(partial);
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let roll = FilmBaseline {
            wb: Balance {
                warmth: value,
                ..partial.wb
            },
            exposure: value,
        };
        assert_eq!(render(roll), expected_pixel);
        assert_eq!(scalar(roll), expected_scalar);
    }

    for sign in [-1., 1.] {
        let endpoint = FilmBaseline {
            exposure: sign * 16.,
            wb: Balance {
                warmth: sign * 1.5,
                tint: -sign * 1.5,
            },
        };
        let pixel = render(endpoint);
        assert!(pixel[..3].iter().all(|v| v.is_finite()));
        assert_ne!(pixel, unchanged);
        for roll in [
            FilmBaseline {
                exposure: sign * f64::MAX,
                ..endpoint
            },
            FilmBaseline {
                wb: Balance {
                    warmth: sign * f64::MAX,
                    tint: -sign * f64::MAX,
                },
                ..endpoint
            },
        ] {
            assert_eq!(render(roll), pixel);
            assert_eq!(scalar(roll), scalar(endpoint));
        }
    }
}

#[test]
fn a_region_can_stop_after_roll_or_include_layers_without_mutating_its_neutral_source() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let domain = Domain {
        bounds: Some([0, 0, 9, 7].into()),
        grid: Grid {
            origin: [51., 73.],
            axes: [[1.2, 0.3], [-0.2, 1.1]],
            pitch: [1.3, 1.2],
            coverage: 8,
        },
    };
    let area = [45, 70, 48, 48].into();
    let roll = FilmBaseline {
        exposure: 1.,
        ..Default::default()
    };
    let global = AdjustmentLayer::global(GradeSettings {
        exposure: -2.,
        ..Default::default()
    });
    let local = AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([45., 70.]),
            end: SourcePoint([93., 118.]),
        },
        strength: 0.5,
        ..AdjustmentLayer::global(GradeSettings {
            exposure: 2.,
            ..Default::default()
        })
    };
    let snapshot = GradingSnapshot::new(vec![global, local]).unwrap();
    let gpu_grade = Grading::new(&device.limits(), roll, snapshot, area).unwrap();
    let grading = gpu_grade.for_grid(domain.grid.coverage);
    let pixels: Vec<_> = (0..63)
        .map(|i| {
            [
                (i % 9) as f32 * 0.13 - 0.5,
                0.3 + i as f32 * 0.025,
                0.7,
                if i % 4 == 0 { 0. } else { (8 | (i % 4)) as f32 },
            ]
        })
        .collect();
    assert!(pixels.iter().any(|p| p[0] < 0.) && pixels.iter().any(|p| p[1] > 1.));
    let source = buffer(&device, &pixels);
    let root = borrowed_input(domain);
    let baseline_image = grading.baseline(root.clone());
    let full_image = grading.compose(root).unwrap();
    assert!(Grading::stage_count(&baseline_image) > 0);
    let region: CellRegion = [2, 1, 5, 4].into();
    let (roll_pixels, roll_work) =
        record(&device, &queue, &renderer, baseline_image, region, &source);
    let (full_pixels, full_work) = record(&device, &queue, &renderer, full_image, region, &source);
    assert_eq!(
        full_work, roll_work,
        "compatible Roll and layer functions do not require another traversal"
    );
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, &source),
        pixels,
        "prefix and full requests preserve the captured neutral samples"
    );
    let mut effect = 0_f64;
    let mut signed_and_hdr = [false; 2];
    for (i, (prefix, complete)) in roll_pixels.iter().zip(&full_pixels).enumerate() {
        let x = region.x + (i as u32 % region.width) as i32;
        let y = region.y + (i as u32 / region.width) as i32;
        let input = pixels[domain.finite().unwrap().index([x, y])];
        if input[3] as u32 & 8 == 0 {
            assert_eq!(*prefix, [0.; 4]);
            assert_eq!(*complete, [0.; 4]);
            continue;
        }
        signed_and_hdr[0] |= input[0] < 0.;
        signed_and_hdr[1] |= input[1] > 1.;
        let expected_roll = DVec3::new(input[0] as f64, input[1] as f64, input[2] as f64) * 2.;
        let [sx, sy] = domain.point([x as f64 + 0.5, y as f64 + 0.5]);
        // A smoothstep on a 48×48 diagonal, half strength; weights scale stops, not pixels.
        let t = ((sx - 45. + sy - 70.) / 96.).clamp(0., 1.);
        let weight = t * t * (3. - 2. * t) * 0.5;
        let expected_full = expected_roll * 0.25 * (2. * weight).exp2();
        effect = effect.max((expected_full - expected_roll).abs().max_element());
        for (actual, expected) in [(prefix, expected_roll), (complete, expected_full)] {
            assert!(actual.iter().all(|v| v.is_finite()));
            assert_eq!(actual[3], input[3]);
            let actual = DVec3::new(actual[0] as f64, actual[1] as f64, actual[2] as f64);
            assert!(
                (actual - expected).abs().max_element() < 2e-5,
                "{actual:?} vs {expected:?}"
            );
        }
    }
    assert_eq!(
        signed_and_hdr,
        [true, true],
        "the requested covered region must exercise signed and HDR input"
    );
    assert!(
        effect > 0.01,
        "the fixture must distinguish a Roll prefix from the complete layer stack"
    );
}

#[test]
fn private_module_slots_preserve_each_captured_resource_when_fused() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let domain = Domain {
        bounds: Some([0, 0, 3, 2].into()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let pixels = [[-0.2, 0.4, 1.3, 0.]; 6];
    let input = buffer(&device, &pixels);
    let uniform = |value: [f32; 4]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::bytes_of(&value),
            usage: wgpu::BufferUsages::UNIFORM,
        })
    };
    let first = uniform([2., 0.25, 0., 0.]);
    let second = uniform([3., 0.5, 0., 0.]);
    let code: Arc<str> = r#"
@group(0) @binding(0)
var<uniform> c: vec4f;

fn times(p: vec4f, pos: vec2f) -> vec4f {
    return vec4f(p.rgb * c.x, p.w);
}

fn add(p: vec4f, pos: vec2f) -> vec4f {
    return vec4f(p.rgb + vec3f(c.y), p.w);
}
"#
    .into();
    let independent: Arc<str> = r#"
@group(0) @binding(0)
var<uniform> d: vec4f;

fn add_other(p: vec4f, pos: vec2f) -> vec4f {
    return vec4f(p.rgb + vec3f(d.y), p.w);
}
"#
    .into();
    let mut work = Vec::new();
    for (resource, bias, module, symbol) in [
        (&first, 0.25, code.clone(), "add"),
        (&second, 0.5, code.clone(), "add"),
        (&first, 0.25, independent, "add_other"),
    ] {
        let root = pointwise(
            borrowed_input(domain),
            Function {
                code: code.clone(),
                symbol: "times",
                bindings: vec![(0, Shared::Buffer(first.clone()).into())],
            },
        );
        let root = pointwise(
            root,
            Function {
                code: module,
                symbol,
                bindings: vec![(0, Shared::Buffer(resource.clone()).into())],
            },
        );
        let (actual, count) = record(
            &device,
            &queue,
            &renderer,
            root,
            domain.finite().unwrap(),
            &input,
        );
        for (actual, source) in actual.iter().zip(pixels) {
            for c in 0..3 {
                assert!((actual[c] - (source[c] * 2. + bias)).abs() < 1e-6);
            }
        }
        work.push(count);
    }
    assert_eq!(
        work,
        [1, 1, 1],
        "linking private module slots does not require an intermediate image"
    );
}

struct Samples(AtomicUsize);

impl Source for Samples {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([7, 3, 2, 1].into()),
            grid: Grid::axis_aligned([0.25, -2.], [0.5, 1.25]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("graded supplied capture fixture"))
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        let bounds = self.domain().finite().unwrap();
        assert!(bounds.contains_region(region));
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok([[1., 0.5, -1., 1.], [2., 1., -2., 2.]]
            [(region.x - bounds.x) as usize..(region.right() - bounds.x) as usize]
            .to_vec())
    }
}

#[test]
fn produced_photographic_values_can_supply_their_captured_group_and_resolve_stage_dependencies() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let scope = context.materializations();
    let data = Arc::new(Samples(AtomicUsize::new(0)));
    let input = source(data.clone());
    let make = |exposure| {
        let grading = Grading::new(
            &device.limits(),
            FilmBaseline {
                exposure,
                ..Default::default()
            },
            GradingSnapshot::new(vec![]).unwrap(),
            crate::geometry::source_region(data.domain().finite().unwrap()).unwrap(),
        )
        .unwrap();
        let grade = grading.compose(input.clone()).unwrap();
        let root = window(
            crate::gaussian::operation::blur(grade.clone(), 0.9).unwrap(),
            [8, 3, 1, 1].into(),
        )
        .unwrap();
        (grade, root)
    };
    let (grade, root) = make(1.0);
    let region = root.domain().finite().unwrap();
    assert_eq!(
        root.region_for(&grade, region).unwrap(),
        Some(data.domain().finite().unwrap())
    );
    assert_eq!(data.0.load(Ordering::Relaxed), 0);
    let request = |context: &Context| {
        context
            .request(
                root.clone(),
                Region {
                    bounds: region,
                    grid: root.domain().grid,
                },
                Tiling {
                    tile: [region.width, region.height],
                },
            )
            .unwrap()
    };
    let value = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                request(&context),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let before = data.0.load(Ordering::Relaxed);
    assert!(before > 0);
    let supplied = SuppliedImage::produced(root.clone(), region, value.clone()).unwrap();
    let cold = Context::new(&device, CachePolicy { generated_bytes: 0 });
    assert!(
        cold.record(request(&cold), cold.materializations(), vec![])
            .is_err()
    );
    let execution = cold
        .record(request(&cold), cold.materializations(), vec![supplied])
        .unwrap();
    let output = buffer(&device, &[[0.; 4]]);
    let mut encoder = device.create_command_encoder(&Default::default());
    execution
        .encode_result(&device, &mut encoder, &output)
        .unwrap();
    queue.submit([encoder.finish()]);
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, &output),
        crate::evaluation_gpu::read_rgba32f(&device, &queue, value.as_buffer().unwrap())
    );
    assert_eq!(
        root.output(region).unwrap().identity(),
        Some(&value.identity)
    );
    let (_, changed) = make(2.0);
    assert!(matches!(
        SuppliedImage::produced(changed, region, value),
        Err(Error::InvalidParameter(
            "supplied storage belongs to a different image value"
        ))
    ));
    assert_eq!(data.0.load(Ordering::Relaxed), before);
}
