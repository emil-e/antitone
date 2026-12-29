use super::*;
use crate::reconstruction::reconstruct_tiled as reconstruct;
mod retention;
use crate::repair::{RepairId, RepairOrigin};
use std::sync::Mutex;

struct ObservedPlate(Arc<Mutex<Vec<CellRegion>>>);
impl Source for ObservedPlate {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([0, 0, 2048, 256].into()),
            ..Plate.domain()
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("regional plate with one damaged sample"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        self.0.lock().unwrap().push(region);
        let mut pixels = Plate.read(region)?;
        if region.contains_region([1745, 41, 1, 1].into()) {
            pixels[region.index([1745, 41])][0] += 1.;
        }
        Ok(pixels)
    }
}

struct Plate;
impl Source for Plate {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([0, 0, 512, 256].into()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("regional signed plate"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right())
                    .map(move |x| [1. + x as f32 / 512., -0.5 - y as f32 / 256., 0.25, 0.75])
            })
            .collect())
    }
}
fn repair(x: u32, offset: i32) -> Repair {
    Repair {
        id: RepairId(u64::from(x)),
        origin: RepairOrigin::Manual,
        mask: RepairMask::new(
            [x, 40],
            [3, 3],
            vec![false, false, false, false, true, false, false, false, false],
        )
        .unwrap(),
        offset: [offset, 32],
    }
}
fn view(repairs: &[Repair]) -> Value {
    let base = source(Arc::new(Plate));
    let domain = Domain {
        bounds: Some([0, 0, 256, 128].into()),
        grid: Grid::axis_aligned([0.; 2], [2.; 2]),
    };
    reconstruct(compose(base, repairs).unwrap(), domain).unwrap()
}
fn query(context: &Context, root: Value) -> Evaluation {
    let domain = root.domain();
    context
        .request(
            root,
            Region {
                bounds: domain.finite().unwrap(),
                grid: domain.grid,
            },
            Tiling { tile: [256, 128] },
        )
        .unwrap()
}
#[test]
fn regional_descriptor_attachment_converges_for_named_and_anonymous_inputs() {
    struct Anonymous;
    impl Source for Anonymous {
        fn domain(&self) -> Domain {
            Plate.domain()
        }
        fn read(&self, _: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            panic!("description attachment must not acquire pixels")
        }
    }
    for named in [true, false] {
        let input: Arc<dyn Source> = if named {
            Arc::new(Plate)
        } else {
            Arc::new(Anonymous)
        };
        let input = source(input);
        let image = reconstruct(
            compose(input, &[repair(40, 32), repair(360, 32)]).unwrap(),
            view(&[]).domain(),
        )
        .unwrap();
        let region = CellRegion::new([0, 0], [128, 128]);
        let requested = image.request(region).unwrap();
        let again = requested.request(region).unwrap();
        assert!(requested.same_definition(&again));
        assert!(
            again
                .output(region)
                .unwrap()
                .same_value(&image.output(region).unwrap()),
            "repeated demand must preserve the regional heal description"
        );
        assert_eq!(requested.identity().is_some(), named);
    }
}

#[test]
fn only_influencing_repair_instructions_change_a_regional_output() {
    let a = repair(40, 32);
    let b = repair(360, 32);
    let original = view(std::slice::from_ref(&a));
    let added = view(&[a.clone(), b.clone()]);
    let left = [0, 0, 128, 128].into();
    let right = [128, 0, 128, 128].into();
    assert!(
        !original.same_definition(&added),
        "full intent must notice the added repair"
    );
    let changed = view(&[repair(40, 48), b]);
    let removed = view(&[a]);
    assert_eq!(original.output(left).unwrap(), added.output(left).unwrap());
    assert_ne!(
        original.output(right).unwrap(),
        added.output(right).unwrap()
    );
    assert_ne!(
        added.output(left).unwrap(),
        changed.output(left).unwrap(),
        "a changed donor must invalidate the target region"
    );
    assert_eq!(added.output(right).unwrap(), changed.output(right).unwrap());
    assert_ne!(
        added.output(right).unwrap(),
        removed.output(right).unwrap(),
        "removal restores original cells rather than keeping stale repair pixels"
    );
}

#[test]
fn a_new_repair_reuses_the_actual_gpu_value_for_an_unchanged_view_region() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    );
    let scope = context.materializations();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let make = |repairs: &[Repair]| {
        let base = source(Arc::new(ObservedPlate(reads.clone())));
        let domain = Domain {
            bounds: Some([0, 0, 1024, 128].into()),
            ..view(&[]).domain()
        };
        reconstruct(compose(base, repairs).unwrap(), domain).unwrap()
    };
    let original = make(&[repair(40, 32)]);
    let changed = make(&[repair(40, 32), repair(1744, 32)]);
    // At 2:1, the first reconstruction unit covers 768 output columns.
    // The added repair must belong to a separate unit.
    let region: CellRegion = [0, 0, 768, 128].into();
    let output = original.output(region).unwrap();
    let held = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                query(&context, original),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let before = scope
        .find_ready::<ImageLayout>(output.identity().unwrap(), |layout| layout.region == region)
        .expect("the regional GPU result must actually have been produced");
    assert!(
        reads.lock().unwrap().iter().any(|r| r.x < 512),
        "the cold calculation must actually acquire unchanged-region inputs"
    );
    reads.lock().unwrap().clear();
    let updated = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                query(&context, changed.clone()),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let after = scope
        .find_ready::<ImageLayout>(
            changed.output(region).unwrap().identity().unwrap(),
            |layout| layout.region == region,
        )
        .unwrap();
    assert!(
        Arc::ptr_eq(&before.image, &after.image),
        "reuse must mean the physical GPU value, not merely equivalent definitions"
    );
    let before_pixels =
        crate::evaluation_gpu::read_rgba32f(&device, &queue, held.as_buffer().unwrap());
    let after_pixels =
        crate::evaluation_gpu::read_rgba32f(&device, &queue, updated.as_buffer().unwrap());
    // The new repair removes one +1 source sample from this 2x2 view cell.
    // Its linear neighbours/donor recover the undamaged ramp's exact cell mean.
    let cell = 20 * 1024 + 872;
    let undamaged = 1. + 1744.5 / 512.;
    assert_eq!(before_pixels[cell][0], undamaged + 0.25);
    assert_eq!(after_pixels[cell][0], undamaged);
    let acquired = reads.lock().unwrap();
    assert!(
        acquired.iter().all(|r| r.x >= 1536),
        "the new frame must consume the retained left tile instead of recomputing it: {acquired:?}"
    );
    drop((held, updated));
}

#[test]
fn regional_and_direct_reconstruction_preserve_ramps_across_tiles_with_no_optional_retention() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let base = source(Arc::new(Plate));
    let repaired = compose(base, &[repair(254, 32)]).unwrap();
    let domain = Domain {
        bounds: Some([0, 0, 256, 128].into()),
        grid: Grid::axis_aligned([0.; 2], [2.; 2]),
    };
    let regional = reconstruct(repaired.clone(), domain).unwrap();
    let direct = crate::reconstruction::reconstruct(repaired, domain).unwrap();
    let read = |node| {
        let mut pixels = vec![[0.; 4]; 256 * 128];
        context
            .read(
                &queue,
                &query(&context, node),
                || false,
                |block, values| {
                    for row in 0..block.height {
                        let from = row as usize * block.width as usize;
                        let to = domain
                            .finite()
                            .unwrap()
                            .index([block.x, block.y + row as i32]);
                        pixels[to..to + block.width as usize]
                            .copy_from_slice(&values[from..from + block.width as usize]);
                    }
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        pixels
    };
    let expected = read(direct);
    let actual = read(regional);
    for (a, b) in actual.iter().zip(expected) {
        for (x, y) in a.iter().zip(b) {
            assert!(
                (x - y).abs() < 2e-6,
                "partitioning must not change sampling or metadata"
            );
        }
    }
    // Exact area averages of the independently authored source ramp, away from repair.
    assert_eq!(actual[0], [1. + 0.5 / 512., -0.5 - 0.5 / 256., 0.25, 0.]);
    assert_ne!(
        actual[0], actual[255],
        "coordinate controls must detect region substitutions or tile-local addressing"
    );
}

#[test]
fn failed_repair_inputs_leave_partial_and_direct_view_regions_available() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let root = view(&[repair(100, 10000)]);
    let read = |bounds| {
        let query = context
            .request(
                root.clone(),
                Region {
                    bounds,
                    grid: root.domain().grid,
                },
                Tiling { tile: [128, 128] },
            )
            .unwrap();
        context.read(&queue, &query, || false, |_, _| Ok(()))
    };
    assert!(
        read([0, 0, 32, 32].into()).unwrap().is_some(),
        "a failed repair elsewhere does not block a partial view"
    );
    assert!(
        read([48, 18, 8, 8].into()).unwrap().is_some(),
        "a view that includes the failed repair also completes with original pixels"
    );
}

#[test]
fn admitted_repairs_keep_partial_views_renderable() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let captured = repair(100, 32);
    let mut repairs = crate::repair::RepairSet::default();
    let id = repairs
        .insert(captured.mask, captured.origin, [10000, 32])
        .unwrap();
    let active = crate::geometry::source_region(Plate.domain().finite().unwrap()).unwrap();
    assert!(
        repairs.require_area(active).is_err(),
        "out-of-bounds donors fail image admission, not just the viewport reaching them"
    );
    repairs.set_offset(id, captured.offset).unwrap();
    repairs.require_area(active).unwrap();
    let root = view(repairs.repairs());
    let read = |bounds| {
        let query = context
            .request(
                root.clone(),
                Region {
                    bounds,
                    grid: root.domain().grid,
                },
                Tiling { tile: [128, 128] },
            )
            .unwrap();
        context.read(
            &queue,
            &query,
            || false,
            |region, pixels| {
                // The plate is affine; Poisson healing restores that plane, and 2x2
                // reconstruction averages original cell centres before returning it.
                for (i, pixel) in pixels.iter().enumerate() {
                    let x = region.x + i as i32 % region.width as i32;
                    let y = region.y + i as i32 / region.width as i32;
                    let expected = [
                        1. + (2. * x as f32 + 0.5) / 512.,
                        -0.5 - (2. * y as f32 + 0.5) / 256.,
                        0.25,
                        0.,
                    ];
                    for (actual, expected) in pixel.iter().zip(expected) {
                        assert!((actual - expected).abs() < 2e-6, "{pixel:?}");
                    }
                }
                Ok(())
            },
        )
    };
    for region in [[0, 0, 32, 32], [48, 18, 8, 8]] {
        assert!(read(region.into()).unwrap().is_some());
    }
}

#[test]
fn regional_units_fit_small_allowances_without_changing_demand() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let root = view(&[repair(40, 32)]);
    // Leave working storage beyond the output itself for upstream reconstruction.
    let region: CellRegion = [0, 0, 32, 32].into();
    let budget = Tiling { tile: [32, 32] };
    let query = context
        .request(
            root.clone(),
            Region {
                bounds: region,
                grid: root.domain().grid,
            },
            budget,
        )
        .unwrap();
    let mut cells = 0;
    context
        .read(
            &queue,
            &query,
            || false,
            |block, pixels| {
                assert!(region.contains_region(block));
                assert_eq!(pixels.len(), block.width as usize * block.height as usize);
                cells += pixels.len();
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        cells, 1024,
        "admission must preserve the complete output request"
    );
}

#[test]
fn unbounded_view_regions_with_negative_origins_keep_real_source_edges() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let repaired = compose(source(Arc::new(Plate)), &[repair(40, 32)]).unwrap();
    let domain = Domain {
        bounds: None,
        grid: Grid::axis_aligned([0.; 2], [2.; 2]),
    };
    let tiled = reconstruct(repaired.clone(), domain).unwrap();
    let direct = crate::reconstruction::reconstruct(repaired, domain).unwrap();
    let region: CellRegion = [-7, -5, 151, 83].into();
    let read = |root| {
        let evaluation = context
            .request(
                root,
                Region {
                    bounds: region,
                    grid: domain.grid,
                },
                Tiling { tile: [151, 83] },
            )
            .unwrap();
        let mut values = vec![[0.; 4]; 151 * 83];
        context
            .read(
                &queue,
                &evaluation,
                || false,
                |part, pixels| {
                    for row in 0..part.height {
                        let from = row as usize * part.width as usize;
                        let to = region.index([part.x, part.y + row as i32]);
                        values[to..to + part.width as usize]
                            .copy_from_slice(&pixels[from..from + part.width as usize]);
                    }
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        values
    };
    let expected = read(direct);
    let actual = read(tiled);
    assert_eq!(
        actual[0],
        [1., -0.5, 0.25, 0.],
        "only real source bounds extend constantly"
    );
    for (a, b) in actual.iter().zip(expected) {
        for (x, y) in a.iter().zip(b) {
            assert!((x - y).abs() < 2e-6);
        }
    }
}

struct Damage;
impl Operation for Damage {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("coarse regional dark control"))
    }
    fn reads(&self, region: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        Ok(vec![Read::new(0, region)])
    }
    fn calculation(
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, crate::evaluation::Error> {
        let inputs = crate::evaluation::value::Calculation::references(inputs);
        let function = Function::new(
            "fn damage(p:vec4f,at:vec2f)->vec4f{if all(vec2i(floor(at))==vec2i(41,41)){return vec4f(0.,0.,0.,p.w);}return p;}",
            "damage",
        );
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?],
            value::Operation::pointwise_function("damaged regional sample", (), function),
        )
        .map(Some)
    }
}
#[test]
fn default_regional_quantum_preserves_the_complete_healed_ramp_and_real_edge_extension() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let original = source(Arc::new(Plate));
    let damaged = Value::from_operation(original.domain(), [original], Damage);
    let mut control = None;
    context
        .read(
            &queue,
            &context
                .request(
                    damaged.clone(),
                    Region {
                        bounds: [41, 41, 1, 1].into(),
                        grid: damaged.domain().grid,
                    },
                    Tiling { tile: [1, 1] },
                )
                .unwrap(),
            || false,
            |_, values| {
                control = Some(values[0]);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        control.unwrap()[..3],
        [0.; 3],
        "the fixture must contain a real damaged target"
    );
    let edge = 256_u32;
    let region = CellRegion::new([0, 0], [3 * edge, edge]);
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let healed = compose(damaged, &[repair(40, 32)]).unwrap();
    let root = reconstruct(healed.clone(), domain).unwrap();
    let budget = Tiling {
        tile: [region.width, region.height],
    };
    let units = root.regions_for(&healed, region, budget).unwrap();
    assert!(
        units.len() > 1 && units.iter().any(|unit| unit.width == edge),
        "exercise the default production quantum across multiple units, not only the small-budget fallback"
    );
    let mut pixels = vec![[0.; 4]; region.width as usize * region.height as usize];
    context
        .read(
            &queue,
            &context
                .request(
                    root,
                    Region {
                        bounds: region,
                        grid: domain.grid,
                    },
                    budget,
                )
                .unwrap(),
            || false,
            |block, values| {
                for row in 0..block.height {
                    let from = row as usize * block.width as usize;
                    let to = region.index([block.x, block.y + row as i32]);
                    pixels[to..to + block.width as usize]
                        .copy_from_slice(&values[from..from + block.width as usize]);
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    for y in 0..region.height {
        for x in 0..region.width {
            let expected = [
                1. + x.min(511) as f32 / 512.,
                -0.5 - y.min(255) as f32 / 256.,
                0.25,
                0.,
            ];
            let actual = pixels[y as usize * region.width as usize + x as usize];
            for (a, b) in actual.into_iter().zip(expected) {
                assert!(
                    (a - b).abs() < 2e-6,
                    "global ramp/metadata or source-edge extension changed at {x},{y}: {actual:?} versus {expected:?}"
                );
            }
        }
    }
}
