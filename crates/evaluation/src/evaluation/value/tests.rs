use super::*;
use crate::evaluation::numeric_fixture::NumericKey;
use crate::value_plate::Plate;
mod contracts;
mod copies;
mod demands;
mod functions;
mod graph;
mod refinement;
mod tables;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn operation_arguments_match_across_constructors_with_numeric_signed_zero() {
    const CONTRACT: &str = "signed zero operation arguments";
    let shader = "fn pixel(p:vec2i,position:vec2f,input:vec4f)->vec4f { return input; }";
    let plain = Operation::new(
        CONTRACT,
        NumericKey(0f32),
        shader,
        "pixel",
        Access::Pointwise,
    );
    let linked =
        Operation::pointwise_function(CONTRACT, NumericKey(-0f32), Function::new(shader, "pixel"));
    assert_eq!(plain.key, linked.key);
    let got = parameters::<NumericKey<f32>>(linked.key.as_ref().unwrap()).unwrap();
    assert!(
        got.0.is_sign_negative(),
        "typed arguments keep the original value"
    );
    let different = Operation::new(
        CONTRACT,
        NumericKey(1f32),
        shader,
        "pixel",
        Access::Pointwise,
    );
    assert_ne!(plain.key, different.key);
}

const AFFINE: &str = r#"
struct Parameters { affine: vec4f }
fn pixel(p: vec2i, position: vec2f, original: vec4f, parameters: Parameters) -> vec4f {
    return vec4f(original.rgb * parameters.affine.x + parameters.affine.y + position.x * 0.01, original.w);
}
"#;
fn affine(input: Value, gain: f64, offset: f64) -> Value {
    pointwise(
        input,
        Operation::new(
            "affine position v1",
            NumericKey([gain, offset]),
            AFFINE,
            "pixel",
            Access::Pointwise,
        )
        .with_uniform("Parameters", &[gain as f32, offset as f32, 0., 0.]),
    )
    .unwrap()
}
fn budget(r: CellRegion) -> Tiling {
    Tiling {
        tile: [r.width, r.height],
    }
}
fn run(
    device: &wgpu::Device,
    queue: &antitone_gpu::submission::Queue,
    value: &Value,
    policy: Policy,
) -> (Vec<[f32; 4]>, WorkCounts) {
    let plan = Plan::with_policy(
        value.clone(),
        value.coverage(),
        budget(value.coverage()),
        policy,
    )
    .unwrap();
    let result = Executor::default()
        .run(device, queue, &plan, || false)
        .unwrap()
        .unwrap();
    (
        super::super::execute::read(device, queue, &result.pixels),
        result.counts,
    )
}

#[test]
fn one_pixel_body_runs_fused_or_materialized_with_private_parameters_and_coordinates() {
    let (device, queue) = crate::evaluation::test_device();
    let plate = Plate::new();
    let reads = plate.reads.clone();
    let region = plate.domain.finite().unwrap();
    let root = affine(affine(source(Arc::new(plate.clone())), 2., 1.), -0.5, 0.25);
    let value = root.request(region).unwrap();
    assert_eq!(
        reads.load(Ordering::Relaxed),
        0,
        "describing values must not obtain pixels"
    );
    let mut counts = Vec::new();
    for policy in [Policy::Materialized, Policy::Composed] {
        let (pixels, physical) = run(&device, &queue, &value, policy);
        assert_eq!(pixels.len(), (region.width * region.height) as usize);
        counts.push(physical);
        for (index, pixel) in pixels.iter().enumerate() {
            let p = [
                region.x + (index % region.width as usize) as i32,
                region.y + (index / region.width as usize) as i32,
            ];
            let original = plate.pixel(p);
            let x = plate.domain.point([p[0] as f64 + 0.5, p[1] as f64 + 0.5])[0];
            for c in 0..3 {
                let expected = -f64::from(original[c]) - 0.25 + x * 0.005;
                assert!(
                    (f64::from(pixel[c]) - expected).abs() < 2e-5,
                    "{p:?}: {pixel:?} expected {expected}"
                );
            }
            assert_eq!(pixel[3].to_bits(), original[3].to_bits());
        }
    }
    assert!(
        counts[1].buffer_allocations < counts[0].buffer_allocations,
        "fusion must avoid actual intermediate allocations"
    );
}

#[test]
fn pixel_world_coordinates_preserve_small_offsets_at_large_integer_cell_origins() {
    let (device, queue) = crate::evaluation::test_device();
    for x in [-1_000_000_000, 1_000_000_000] {
        let area = CellRegion::new([x, 3], [7, 5]);
        let domain = Domain {
            bounds: Some(area),
            grid: Grid::axis_aligned([2. - f64::from(x) * 0.5, -1.], [0.5, 2.]),
        };
        let value = Value::new(
            domain,
            area,
            vec![],
            Operation::new(
                "world-coordinate witness v1",
                (),
                "fn pixel(p: vec2i, position: vec2f) -> vec4f { return vec4f(position, 1.0, 0.5); }",
                "pixel",
                Access::Pointwise,
            ),
        )
        .unwrap();
        for policy in [Policy::Materialized, Policy::Composed] {
            let (pixels, _) = run(&device, &queue, &value, policy);
            assert_eq!(pixels.len(), (area.width * area.height) as usize);
            for (i, actual) in pixels.iter().enumerate() {
                let cell = [
                    f64::from(area.x) + (i % area.width as usize) as f64 + 0.5,
                    f64::from(area.y) + (i / area.width as usize) as f64 + 0.5,
                ];
                let expected = domain.point(cell);
                assert_eq!(actual[0], expected[0] as f32, "cell {cell:?}");
                assert_eq!(actual[1], expected[1] as f32, "cell {cell:?}");
                assert_eq!(&actual[2..], &[1., 0.5]);
            }
        }
    }
}

#[test]
fn matching_value_keys_reuse_supersets_and_pass_through_without_source_reads() {
    struct Identity;
    impl super::super::Operation for Identity {
        fn describe(
            &self,
            output: Output,
            inputs: &[crate::evaluation::value::Value],
            _requested: &[CellRegion],
        ) -> Result<Output, Error> {
            inputs[0].output(output.region)
        }

        fn calculation(
            self: std::sync::Arc<Self>,
            inputs: &[crate::evaluation::value::Value],
            _: Domain,
            r: CellRegion,
            _budget: crate::evaluation::Tiling,
        ) -> Result<Option<crate::evaluation::value::Calculation>, Error> {
            let inputs = crate::evaluation::value::Calculation::references(inputs);
            Ok(Some(inputs[0].request(r)?))
        }
    }
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 4 << 20,
        },
    );
    let plate = Plate::new();
    let reads = plate.reads.clone();
    let full = plate.domain.finite().unwrap();
    let node = affine(source(Arc::new(plate.clone())), 1.5, 0.25);
    let big = node.request(full).unwrap();
    let small = CellRegion::new([-2, 6], [5, 4]);
    let small_value = node.request(small).unwrap();
    assert_eq!(
        big.identity(),
        small_value.identity(),
        "coverage is not a mathematical argument of this operation"
    );
    let scope = context.materializations();
    let first = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                context
                    .request(
                        node.clone(),
                        Region {
                            bounds: full,
                            grid: node.domain().grid,
                        },
                        budget(full),
                    )
                    .unwrap(),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let before = reads.load(Ordering::Relaxed);
    assert!(before > 0);
    let pass = Value::from_operation(node.domain(), [node], Identity);
    let (output, descriptions) = testing::observe(0, || pass.output(small).unwrap());
    assert_eq!(descriptions, 0);
    assert_eq!(output.identity(), small_value.identity());
    let returned = pass.request(small).unwrap();
    assert_eq!(returned.identity(), small_value.identity());
    let second = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                context
                    .request(
                        pass.clone(),
                        Region {
                            bounds: small,
                            grid: pass.domain().grid,
                        },
                        budget(small),
                    )
                    .unwrap(),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    assert!(Arc::ptr_eq(&first.image, &second.image));
    assert_eq!(second.descriptor.region, full);
    assert_eq!(reads.load(Ordering::Relaxed), before);
    let (pixels, stats) = run_cached(&context, &queue, &pass, small);
    for (index, pixel) in pixels.iter().enumerate() {
        let p = [
            small.x + (index % small.width as usize) as i32,
            small.y + (index / small.width as usize) as i32,
        ];
        let base = plate.pixel(p);
        let x = plate.domain.point([p[0] as f64 + 0.5, p[1] as f64 + 0.5])[0];
        for c in 0..3 {
            let expected = f64::from(base[c]) * 1.5 + 0.25 + x * 0.01;
            assert!(
                (f64::from(pixel[c]) - expected).abs() < 2e-5,
                "cached subregion {p:?}: {pixel:?}, expected {expected}"
            );
        }
        assert_eq!(pixel[3].to_bits(), base[3].to_bits());
    }
    assert_eq!(pixels.len(), (small.width * small.height) as usize);
    assert_eq!(
        stats.source_cells, 0,
        "the cached containing value must be consumed, not merely discoverable"
    );
    assert_eq!(reads.load(Ordering::Relaxed), before);
}
fn run_cached(
    context: &Context,
    queue: &antitone_gpu::submission::Queue,
    node: &Value,
    coverage: CellRegion,
) -> (Vec<[f32; 4]>, WorkCounts) {
    let evaluation = context
        .request(
            node.clone(),
            Region {
                bounds: coverage,
                grid: node.domain().grid,
            },
            budget(coverage),
        )
        .unwrap();
    let mut pixels = Vec::new();
    let counts = context
        .read(
            queue,
            &evaluation,
            || false,
            |_, block| {
                pixels.extend_from_slice(block);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    (pixels, counts)
}

#[test]
fn materialized_chain_recycles_retired_scratch_without_overwriting_active_inputs() {
    let (device, queue) = crate::evaluation::test_device();
    let plate = Plate::new();
    let mut image = source(Arc::new(plate.clone()));
    let steps = [(1.1, -0.2), (0.7, 0.3), (1.3, -0.5), (0.9, 0.15)];
    for (gain, offset) in steps {
        image = affine(image, gain, offset);
    }
    let region = plate.domain.finite().unwrap();
    let plan = Plan::with_policy(image, region, budget(region), Policy::Materialized).unwrap();
    assert_eq!(plan.tiles.len(), 1);
    let tile = &plan.tiles[0];
    assert_eq!(
        tile.fragment
            .work
            .iter()
            .filter(|work| matches!(work, Work::Compute { .. }))
            .count(),
        steps.len()
    );
    let images = |resources: &[Storage]| {
        resources
            .iter()
            .filter(|resource| matches!(resource, Storage::Buffer(_)))
            .count()
    };
    assert!(
        images(&tile.slots) < images(&tile.fragment.resources),
        "the fixture must actually recycle a retired image allocation"
    );
    assert!(plan.scheduled_bytes() < tile.fragment.resources.iter().map(Storage::bytes).sum());
    let execution = execute::Executor::default()
        .run(&device, &queue, &plan, || false)
        .unwrap()
        .unwrap();
    let actual = execute::read(&device, &queue, &execution.pixels);
    for (index, pixel) in actual.iter().enumerate() {
        let cell = [
            region.x + (index as u32 % region.width) as i32,
            region.y + (index as u32 / region.width) as i32,
        ];
        let original = plate.pixel(cell);
        let position = plate
            .domain
            .point(cell.map(|coordinate| f64::from(coordinate) + 0.5));
        let mut expected = original.map(f64::from);
        for (gain, offset) in steps {
            for value in &mut expected[..3] {
                *value =
                    *value * f64::from(gain as f32) + f64::from(offset as f32) + position[0] * 0.01;
            }
        }
        for channel in 0..3 {
            assert!(
                (f64::from(pixel[channel]) - expected[channel]).abs() < 2e-5,
                "{cell:?}/{channel}: {pixel:?}, expected {expected:?}"
            );
        }
        assert_eq!(pixel[3].to_bits(), original[3].to_bits());
    }
}
