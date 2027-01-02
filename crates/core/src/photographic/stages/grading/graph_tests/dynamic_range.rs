use super::*;
use crate::{
    color::Balance,
    grade::{ContrastSettings, DynamicRange},
};

const RANGE: DynamicRange = DynamicRange {
    shadows: 0.3125,
    highlights: -0.21875,
};

fn snapshot(mut layer: AdjustmentLayer, range: DynamicRange) -> GradingSnapshot {
    layer.grade.dynamic_range = range;
    GradingSnapshot::new(vec![layer]).unwrap()
}

fn grading(limits: &wgpu::Limits, grade: GradingSnapshot, area: CellRegion) -> Grading {
    Grading::new(
        limits,
        Default::default(),
        grade,
        crate::geometry::source_region(area).unwrap(),
    )
    .unwrap()
}

#[test]
fn inactive_dynamic_range_does_not_change_the_grade_or_request_neighbours() {
    let area = [7, 3, 2, 1].into();
    let input = source(Arc::new(Samples(AtomicUsize::new(0))));
    let global = AdjustmentLayer::global(GradeSettings::default());
    let limits = wgpu::Limits::default();
    for layer in [
        AdjustmentLayer {
            enabled: false,
            ..global
        },
        AdjustmentLayer {
            strength: 0.,
            ..global
        },
        AdjustmentLayer {
            invert: true,
            ..global
        },
    ] {
        let s = snapshot(layer, RANGE);
        let grade = grading(&limits, s, area);
        assert!(!grade.has_dynamic_range());
        assert!(grade.layers(input.clone()).unwrap().same_capture(&input));
    }
    let plain = GradingSnapshot::new(vec![global]).unwrap();
    assert!(
        grading(&limits, plain.clone(), area)
            .layers(input.clone())
            .unwrap()
            .same_capture(&input)
    );
    assert!(
        plain
            .with_project_grade(GradeSettings {
                dynamic_range: DynamicRange {
                    shadows: f64::NAN,
                    ..RANGE
                },
                ..Default::default()
            })
            .is_err()
    );
    assert!(
        snapshot(global, RANGE)
            .apply_rgb(DVec3::ONE, SourcePoint([7.5, 3.5]))
            .is_err()
    );
}

#[test]
fn a_resident_dynamic_range_grade_requires_the_whole_photo_lattice() {
    use crate::photographic::camera::SourceGeometry;
    let grade = grading(
        &wgpu::Limits::default(),
        GradingSnapshot::new(vec![])
            .unwrap()
            .with_project_grade(GradeSettings {
                dynamic_range: RANGE,
                ..Default::default()
            })
            .unwrap(),
        [7, 3, 32, 24].into(),
    );
    let proxy = SourceGeometry::new([7, 3, 32, 24], [16, 12]).unwrap();
    let patch = SourceGeometry::new([7, 3, 16, 12], [16, 12]).unwrap();
    grade.require_geometry(Some(proxy)).unwrap();
    assert!(grade.require_geometry(Some(patch)).is_err());
    assert!(grade.require_geometry(None).is_err());
    #[cfg(feature = "export")]
    {
        let pair = SourceGeometry::original_pair([[7, 3], [7, 27]], [32, 24]).unwrap();
        assert!(grade.require_geometry(Some(pair)).is_err());
    }
}

#[test]
fn a_layer_analyses_balanced_pixels_but_not_its_strengths_or_later_contrast() {
    let input = source(Arc::new(Samples(AtomicUsize::new(0))));
    let area = input.domain().finite().unwrap();
    let limits = wgpu::Limits::default();
    let settings = GradeSettings {
        exposure: 0.75,
        wb: Balance {
            warmth: 0.25,
            tint: -0.2,
        },
        contrast: ContrastSettings {
            amount: 1.3,
            ..Default::default()
        },
        ..Default::default()
    };
    let grade = |settings, range| {
        let s = snapshot(AdjustmentLayer::global(settings), range);
        grading(&limits, s, area).layers(input.clone()).unwrap()
    };
    let original = grade(settings, RANGE);
    let response = &original.inputs()[1];
    let balanced = grade(
        GradeSettings {
            wb: settings.wb,
            exposure: settings.exposure,
            ..Default::default()
        },
        DynamicRange::default(),
    );
    assert!(response.inputs()[0].same_definition(&balanced));
    for edit in [
        grade(
            settings,
            DynamicRange {
                shadows: -0.25,
                ..RANGE
            },
        ),
        grade(
            GradeSettings {
                contrast: ContrastSettings::default(),
                ..settings
            },
            RANGE,
        ),
    ] {
        assert!(!edit.same_definition(&original));
        assert!(edit.inputs()[1].same_definition(response));
    }
    for edit in [
        grade(
            GradeSettings {
                exposure: 0.5,
                ..settings
            },
            RANGE,
        ),
        grade(
            GradeSettings {
                wb: Balance::default(),
                ..settings
            },
            RANGE,
        ),
    ] {
        assert!(!edit.inputs()[1].same_definition(response));
    }
}

struct Landscape(CellRegion);

fn small_landscape() -> Landscape {
    Landscape([11, 17, 211, 159].into())
}

impl Source for Landscape {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(self.0),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(("dynamic range landscape", self.0)))
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| {
                    let base = if y < 67 + (x % 13) { 1.8 } else { 0.016 };
                    let v = base * (1. + 0.025 * ((x ^ y) % 18) as f32);
                    [v, 0.8 * v, 1.1 * v, 0.]
                })
            })
            .collect())
    }
}

fn stack(exposure: f64, shadows: f64, highlights: f64) -> GradingSnapshot {
    let photo = AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([25., 20.]),
            end: SourcePoint([150., 50.]),
        },
        ..AdjustmentLayer::global(GradeSettings {
            exposure,
            ..Default::default()
        })
    };
    snapshot(photo, DynamicRange { shadows, ..RANGE })
        .with_project_grade(GradeSettings {
            exposure: 0.25,
            dynamic_range: DynamicRange {
                shadows: -0.1,
                highlights,
            },
            contrast: ContrastSettings {
                amount: 1.15,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap()
}

fn place(pixels: &mut [[f32; 4]], bounds: CellRegion, region: CellRegion, block: &[[f32; 4]]) {
    for (y, row) in (region.y..region.bottom()).zip(block.chunks_exact(region.width as usize)) {
        let start = bounds.index([region.x, y]);
        pixels[start..start + row.len()].copy_from_slice(row);
    }
}

#[test]
fn stacked_slider_edits_reuse_only_the_unchanged_response_fields() {
    let (device, queue) = crate::gpu::test_device();
    let ctx = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    );
    let source = source(Arc::new(small_landscape()));
    let bounds = source.domain().finite().unwrap();
    let render = |snapshot| {
        let image = grading(&device.limits(), snapshot, bounds)
            .compose(source.clone())
            .unwrap();
        let request = Demand::full(image).unwrap();
        let mut pixels = vec![[f32::NAN; 4]; (bounds.width * bounds.height) as usize];
        let (_, stats) = diagnostics::record(|| {
            ctx.read(
                &queue,
                &request,
                || false,
                |region, block| {
                    place(&mut pixels, bounds, region, block);
                    Ok(())
                },
            )
            .unwrap()
            .unwrap()
        });
        (pixels, stats.encoded_work().compute_passes)
    };
    let (a, cold) = render(stack(0.75, 0.125, 0.125));
    let (b, outer) = render(stack(0.75, 0.125, 0.25));
    let (c, inner) = render(stack(0.75, 0.25, 0.25));
    let (d, upstream) = render(stack(0.5, 0.25, 0.25));
    assert!(
        outer > 0 && outer < inner && inner < cold && inner < upstream,
        "passes: outer={outer}, inner={inner}, upstream={upstream}, cold={cold}"
    );
    for (before, after) in [(&a, &b), (&b, &c), (&c, &d)] {
        assert!(
            before
                .iter()
                .zip(after)
                .any(|(x, y)| (x[1] - y[1]).abs() > 0.001)
        );
    }
    ctx.evict_optional();
    assert_eq!(render(stack(0.75, 0.25, 0.25)).0, c);
}

#[cfg(all(feature = "export", target_os = "macos"))]
#[test]
fn masked_photo_then_project_dynamic_range_is_independent_of_straightened_export_blocks() {
    let size = [145, 103];
    let mut tiled = Vec::new();
    for y in (0..size[1]).step_by(47) {
        for x in (0..size[0]).step_by(61) {
            tiled.push(CellRegion::new(
                [x as i32, y as i32],
                [(size[0] - x).min(61), (size[1] - y).min(47)],
            ));
        }
    }
    let whole = [CellRegion::new([0, 0], size)];
    compare_straightened(
        small_landscape(),
        stack(0.5, 0.3, -0.225),
        size,
        40,
        &[&whole, &tiled],
    );
}

#[cfg(all(feature = "export", target_os = "macos"))]
#[test]
fn stacked_neighbourhoods_share_work_across_straightened_deliveries_without_retention() {
    let grade = GradeSettings {
        exposure: 0.25,
        dynamic_range: RANGE,
        ..Default::default()
    };
    let stack = GradingSnapshot::new(vec![
        AdjustmentLayer::global(grade),
        AdjustmentLayer::global(grade),
    ])
    .unwrap()
    .with_project_grade(grade)
    .unwrap();
    let landscape = Landscape(CellRegion::new([0, 0], [2304, 1280]));
    let (together, separate) = compare_straightened(landscape, stack, [2048, 1024], 1024, &[]);
    assert!(
        together < separate,
        "expected fewer passes: {together} vs {separate}"
    );
}

#[cfg(all(feature = "export", target_os = "macos"))]
fn compare_straightened(
    landscape: Landscape,
    snapshot: GradingSnapshot,
    size: [u32; 2],
    max_rows: u32,
    forced: &[&[CellRegion]],
) -> (u64, u64) {
    use crate::{
        geometry::Composition,
        rendering::execution::{self, OutputBlock, SampleEncoding},
    };
    let (device, queue) = crate::gpu::test_device();
    let ctx = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let input = source(Arc::new(landscape));
    let area = input.domain().finite().unwrap();
    let grade = grading(&device.limits(), snapshot, area);
    let definition = grade.compose(input).unwrap();
    let composition = Composition::with_crop(
        grade.area(),
        Default::default(),
        Default::default(),
        Some(crate::crop::Crop {
            center: [
                f64::from(area.x) + f64::from(area.width) / 2.,
                f64::from(area.y) + f64::from(area.height) / 2.,
            ],
            size,
            angle: 0.053,
        }),
    )
    .unwrap();
    let request = || execution::Request {
        definition: definition.clone(),
        composition,
        encoding: SampleEncoding::LinearFloat,
    };
    let [width, height] = composition.size();
    let bounds = CellRegion::new([0, 0], [width, height]);
    let copy = |pixels: &mut [[f32; 4]], region, block| {
        let OutputBlock::Linear(data) = block else {
            unreachable!()
        };
        place(pixels, bounds, region, &data);
    };
    let mut output = vec![[f32::NAN; 4]; (width * height) as usize];
    let mut regions = Vec::new();
    let (_, shared) = diagnostics::record(|| {
        execution::execute_scanlines(
            &ctx,
            &queue,
            request(),
            max_rows,
            |band_height, next, complete| {
                assert!(band_height <= max_rows);
                while let Some((region, block)) = next()? {
                    regions.push(region);
                    copy(&mut output, region, block);
                }
                complete()
            },
            || Ok(()),
        )
        .unwrap()
    });
    assert!(regions.len() > 1);
    assert!(output.iter().flatten().all(|v| v.is_finite()));

    // Replay the compiler's exact cuts and visit order, changing only sharing.
    let independent = |regions: &[CellRegion]| {
        let capacity = [
            regions.iter().map(|r| r.width).max().unwrap(),
            regions.iter().map(|r| r.height).max().unwrap(),
        ];
        let mut pixels = vec![[f32::NAN; 4]; output.len()];
        let (_, stats) = diagnostics::record(|| {
            execution::execute_blocks(
                &ctx,
                &queue,
                request(),
                capacity,
                |render, complete| {
                    for &region in regions {
                        let [x, y, w, h] = region.packed();
                        copy(&mut pixels, region, render([x, y], [w, h])?);
                    }
                    complete()
                },
                || Ok(()),
            )
            .unwrap()
        });
        for (i, (actual, expected)) in output.iter().zip(&pixels).enumerate() {
            assert_eq!(actual, expected, "different reconstruction at pixel {i}");
        }
        stats.encoded_work().compute_passes
    };
    let separate = independent(&regions);
    for blocks in forced {
        independent(blocks);
    }
    (shared.encoded_work().compute_passes, separate)
}

#[test]
fn dynamic_range_targets_post_exposure_grey_before_contrast() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let region = CellRegion::new([0, 0], [7, 3]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let layer = AdjustmentLayer::global(GradeSettings {
        exposure: 1.,
        contrast: ContrastSettings {
            amount: 1.5,
            ..Default::default()
        },
        ..Default::default()
    });
    let range = DynamicRange {
        shadows: 1.,
        highlights: -1.,
    };
    let graph = grading(&device.limits(), snapshot(layer, range), region)
        .layers(borrowed_input(domain))
        .unwrap();
    for stops in [-5., 0., 5.] {
        let value = 0.18 * f32::exp2(stops - 1.);
        let input = buffer(&device, &[[value, value, value, 2.]; 21]);
        let (actual, _) = record(&device, &queue, &renderer, graph.clone(), region, &input);
        // Flat fields have no Laplacian detail. At five stops the smoothstep
        // argument is 1/sqrt(2), then contrast scales distance from grey.
        let inward = 8. * 0.5 * (3. - 2_f64.sqrt());
        let compressed = f64::from(stops) / (1. + inward / 5.);
        let expected = 0.18 * (1.5 * compressed).exp2();
        for pixel in actual {
            assert_eq!(pixel[3], 2.);
            for channel in &pixel[..3] {
                assert!(
                    (f64::from(*channel) / expected - 1.).abs() < 0.0001,
                    "{pixel:?} vs {expected}"
                );
            }
        }
    }
}

fn grade_strip(values: &[f32]) -> impl Fn(f64, f64) -> Vec<f32> {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let region = CellRegion::new([0, 0], [values.len() as u32, 1]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let pixels = values.iter().map(|&v| [v, v, v, 0.]).collect::<Vec<_>>();
    let input = buffer(&device, &pixels);
    move |shadows, highlights| {
        let settings = snapshot(
            AdjustmentLayer::global(Default::default()),
            DynamicRange {
                shadows,
                highlights,
            },
        );
        let graph = grading(&device.limits(), settings, region)
            .layers(borrowed_input(domain))
            .unwrap();
        record(&device, &queue, &renderer, graph, region, &input)
            .0
            .into_iter()
            .map(|pixel| pixel[1])
            .collect()
    }
}

#[test]
fn equal_strength_steps_give_equal_inward_stops_at_four_ev() {
    // At four stops the flat-patch weight is smoothstep(4 / sqrt(4² + 5²)).
    let t = 4. / 41_f64.sqrt();
    let full_outward = 8. * t * t * (3. - 2. * t);
    let full_inward = 4. * full_outward / (4. + full_outward);
    for side in [-1_f64, 1.] {
        let input = 0.18 * (side * 4.).exp2() as f32;
        let patch = [input; 7];
        let render = grade_strip(&patch);
        let shift = |strength| {
            let pixels = if side < 0. {
                render(strength, 0.)
            } else {
                render(0., strength)
            };
            side * (f64::from(pixels[3]) / f64::from(input)).log2()
        };
        for amount in [0.001, 0.25, 0.5, 0.75, 1.] {
            let inward = -shift(-side * amount);
            let outward = shift(side * amount);
            let expected = full_inward * amount;
            assert!(
                (inward - expected).abs() < 1e-5,
                "{side} {amount}: {inward}"
            );
            // Both signs request the same shift; only inward motion tapers.
            let tapered = 4. * outward / (4. + outward);
            assert!(
                (tapered - expected).abs() < 1e-5,
                "{side} {amount}: {outward}"
            );
        }
    }
}

#[test]
fn compression_keeps_the_ramp_ordered_on_both_sides_of_middle_grey() {
    let values = (-1024..=1024)
        .map(|i| 0.18 * (i as f32 / 128.).exp2())
        .collect::<Vec<_>>();
    let render = grade_strip(&values);
    let mut previous = values.clone();
    for strength in [0.125, 0.5, 0.75, 1.] {
        let actual = render(strength, -strength);
        for (i, pair) in actual.windows(2).enumerate() {
            assert!(pair[0] < pair[1], "strength {strength} at {i}: {pair:?}");
        }
        assert!((actual[1024] - 0.18).abs() < 1e-6);
        for (i, (&a, &b)) in previous.iter().zip(&actual).enumerate() {
            if i < 1024 {
                assert!(a <= b && b < 0.18, "strength {strength} at {i}: {a} -> {b}");
            } else if i > 1024 {
                assert!(a >= b && b > 0.18, "strength {strength} at {i}: {a} -> {b}");
            }
        }
        assert!(actual[512] > previous[512] && actual[1536] < previous[1536]);
        previous = actual;
    }
    let brighter = render(0., 1.);
    assert_eq!(&brighter[..1024], &values[..1024]);
    assert!(brighter[1536] > values[1536]);
    let darker = render(0., -1.);
    assert_eq!(&darker[..1024], &values[..1024]);
    assert!(darker[1536] < values[1536]);
}

#[test]
fn strong_compression_retains_texture_without_pushing_edge_pixels_across_grey() {
    let values = (0..256)
        .map(|i| {
            let base = [-3., -0.07, 0.07, 3.][i / 64];
            let texture = if i % 2 == 0 { -0.04 } else { 0.04 };
            0.18 * f32::exp2(base + texture)
        })
        .collect::<Vec<_>>();
    let compressed = grade_strip(&values)(1., -1.);
    for (&before, &after) in values.iter().zip(&compressed) {
        if before < 0.18 {
            assert!(before <= after && after < 0.18);
        } else {
            assert!(before >= after && after > 0.18);
        }
    }
    for i in [32, 224] {
        let contrast = (compressed[i + 1] / compressed[i]).log2();
        // A flat-patch curve would leave less than half the 0.08 EV texture.
        assert!(contrast > 0.04, "remaining detail {contrast} EV");
    }
}

#[test]
fn mask_weights_only_the_applied_field_and_preserves_signed_channel_ratios() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let region = CellRegion::new([0, 0], [65, 9]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let values: Vec<_> = (0..65 * 9)
        .map(|i| {
            let y = if i % 65 < 24 {
                0.005
            } else {
                0.015 + 0.01 * ((i / 3) % 5) as f32
            };
            [-y * 0.1, y, 2. * y, 4.]
        })
        .collect();
    let input = buffer(&device, &values);
    let global = AdjustmentLayer::global(GradeSettings::default());
    let gradient = AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([18.5, 0.5]),
            end: SourcePoint([46.5, 0.5]),
        },
        strength: 0.7,
        invert: true,
        ..global
    };
    let render = |layer, camera| {
        let graph = grading(&device.limits(), snapshot(layer, RANGE), region)
            .with_camera_coordinates(camera)
            .layers(borrowed_input(domain))
            .unwrap();
        record(&device, &queue, &renderer, graph, region, &input).0
    };
    let full = render(global, None);
    let masked = render(gradient, None);
    let camera = crate::photographic::camera::SourceGeometry::new([0, 0, 65, 9], [65, 9]).unwrap();
    assert_eq!(masked, render(gradient, Some(camera)));
    for (i, pixel) in masked.iter().enumerate() {
        let point = SourcePoint([(i % 65) as f64 + 0.5, (i / 65) as f64 + 0.5]);
        let weight = gradient.weight(point).unwrap();
        let gain = f64::from(full[i][1] / values[i][1]);
        assert!(gain > 1.01);
        if weight == 0. {
            assert_eq!(*pixel, values[i]);
        }
        for c in 0..3 {
            let ratio = f64::from(pixel[c] / values[i][c]);
            assert!((ratio - gain.powf(weight)).abs() < 0.00001);
        }
        assert_eq!(pixel[3], 4.);
    }
}
