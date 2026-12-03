use super::test_support::shift_cells;
use super::tests::{Authored, fixture, make_plan_with_policy};
use super::*;

const DELTA: [i32; 2] = [2, -3];

fn chain(data: &Authored, sample_first: bool) -> Value {
    let domain = data.domain();
    let mut image = source(Arc::new(data.clone()));
    if sample_first {
        image = shift_cells(image, domain, DELTA);
    }
    image = pointwise(
        image,
        Function::new(
            "fn rgb_first(p: vec4f, position: vec2f) -> vec4f {
                return vec4f(p.rgb * 0.5 - 0.75, p.w);
            }",
            "rgb_first",
        ),
    );
    image = pointwise(
        image,
        Function::new(
            "fn rgb_second(p: vec4f, position: vec2f) -> vec4f {
                return vec4f(p.rgb + vec3f(0.25, position.x * 0.005, 0.0), p.w);
            }",
            "rgb_second",
        ),
    );
    if !sample_first {
        image = shift_cells(image, domain, DELTA);
    }
    image
}

fn scalar(data: &Authored, sample_first: bool) -> Vec<[f64; 4]> {
    let area = data.domain().finite().unwrap();
    let samples = data.read(area).unwrap();
    (area.y..area.bottom())
        .flat_map(|y| {
            let samples = &samples;
            (area.x..area.right()).map(move |x| {
                let sx = (x + DELTA[0]).min(area.right() - 1);
                let sy = (y + DELTA[1]).max(area.y);
                let [r, g, b, flags] = samples[area.index([sx, sy])].map(f64::from);
                let grade_x = f64::from(if sample_first { x } else { sx }) + 0.5;
                [
                    r / 2. - 0.5,
                    g / 2. - 0.75 + grade_x * 0.005,
                    b / 2. - 0.75,
                    flags,
                ]
            })
        })
        .collect()
}

fn check_pixels(expected: &[[f64; 4]], actual: &[[f32; 4]]) {
    assert_eq!(expected.len(), actual.len());
    for (expected, actual) in expected.iter().zip(actual) {
        for c in 0..3 {
            assert!(
                (expected[c] - f64::from(actual[c])).abs() < 2e-5,
                "{actual:?} vs {expected:?}"
            );
        }
        assert_eq!(expected[3], f64::from(actual[3]));
    }
}

#[test]
fn fused_values_preserve_acquisition_and_pixels_with_lower_transient_storage() {
    let (device, queue) = test_device();
    let data = fixture();
    for sample_first in [false, true] {
        let root = chain(&data, sample_first);
        let budget = [13, 11];
        let baseline = make_plan_with_policy(root.clone(), budget, Policy::Materialized);
        let composed = make_plan_with_policy(root, budget, Policy::Composed);
        assert!(composed.scheduled_bytes() < baseline.scheduled_bytes());
        assert_eq!(baseline.tiles.len(), composed.tiles.len());
        assert!(composed.tiles.len() > 1);
        assert!(composed.scheduled_bytes() <= 32 << 20);
        for (before, after) in baseline.tiles.iter().zip(&composed.tiles) {
            let regions = |tile: &Tile| {
                tile.fragment
                    .work
                    .iter()
                    .filter_map(|work| match work {
                        Work::Upload { output, .. } => Some(output.region),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                regions(before),
                regions(after),
                "fusion must preserve acquisition dependencies"
            );
            assert!(after.fragment.work.len() < before.fragment.work.len());
            assert_eq!(
                after.last_use[after.result.resource.0],
                after.fragment.work.len()
            );
            let maps = after.fragment.work.iter().filter(|work| matches!(
                work,
                Work::Compute { code, .. } if code.contains("rgb_first") || code.contains("rgb_second")
            )).count();
            assert_eq!(
                maps, 1,
                "the two authored pointwise functions share a dispatch"
            );
        }

        let render = |plan: &Plan| {
            let result = execute::Executor::default()
                .run(&device, &queue, plan, || false)
                .unwrap()
                .unwrap();
            assert_eq!(result.counts.submissions, plan.tiles.len());
            execute::read(&device, &queue, &result.pixels)
        };
        let before = render(&baseline);
        let after = render(&composed);
        check_pixels(&scalar(&data, sample_first), &after);
        let expected_before = before.iter().map(|p| p.map(f64::from)).collect::<Vec<_>>();
        check_pixels(&expected_before, &after);
    }
}

#[test]
fn sampling_an_effect_result_is_not_a_mandatory_image_allocation() {
    let (device, queue) = test_device();
    let data = fixture();
    let plan = make_plan_with_policy(chain(&data, false), [13, 11], Policy::Composed);
    for tile in &plan.tiles {
        let compute = tile
            .fragment
            .work
            .iter()
            .filter(|work| matches!(work, Work::Compute { .. }))
            .count();
        assert_eq!(
            compute, 1,
            "sampling the pointwise effect should not require its own intermediate image"
        );
    }
    let result = execute::Executor::default()
        .run(&device, &queue, &plan, || false)
        .unwrap()
        .unwrap();
    let actual = execute::read(&device, &queue, &result.pixels);
    check_pixels(&scalar(&data, false), &actual);
}

#[test]
fn composed_pixel_functions_keep_private_resources_and_original_positions() {
    let (device, queue) = crate::evaluation::test_device();
    let data = fixture();
    let area = data.domain().finite().unwrap();
    let pixels = data.read(area).unwrap();
    let module = r#"
struct Controls { affine: vec4f }
@group(0) @binding(0) var<uniform> controls: Controls;
const POSITION_GAIN: f32 = 0.01;
fn apply(pixel: vec4f, position: vec2f) -> vec4f {
    return vec4f(pixel.rgb * controls.affine.x + controls.affine.y + position.x * POSITION_GAIN, pixel.w);
}
"#;
    let first = pointwise(
        source(Arc::new(data)),
        Function::new(module, "apply").with_uniform(0, &[2.0f32, 1., 0., 0.]),
    );
    let root = pointwise(
        first,
        Function::new(module, "apply").with_uniform(0, &[-0.5f32, 0.25, 0., 0.]),
    );
    let budget = Tiling { tile: [13, 11] };
    let plans = [Policy::Materialized, Policy::Composed]
        .map(|policy| Plan::with_policy(root.clone(), area, budget, policy).unwrap());
    assert_eq!(
        plans[1].tiles[0]
            .fragment
            .work
            .iter()
            .filter(|work| matches!(work, Work::Compute { .. }))
            .count(),
        1
    );
    for plan in plans {
        let result = execute::Executor::default()
            .run(&device, &queue, &plan, || false)
            .unwrap()
            .unwrap();
        let actual = execute::read(&device, &queue, &result.pixels);
        for (i, (input, output)) in pixels.iter().zip(actual).enumerate() {
            let x = f64::from(area.x) + (i % area.width as usize) as f64 + 0.5;
            for c in 0..3 {
                // Apply the two authored affine functions analytically, including source position.
                let expected = -f64::from(input[c]) - 0.25 + x * 0.005;
                assert!(
                    (f64::from(output[c]) - expected).abs() < 1e-6,
                    "{i}/{c}: {output:?}"
                );
            }
            assert_eq!(output[3], input[3]);
        }
    }
}

#[test]
fn an_independently_authored_pixel_function_composes_with_sampling() {
    use super::CellRegion as Rect;

    struct Gain;

    impl Operation for Gain {
        fn reads(&self, r: Rect) -> Result<Vec<crate::evaluation::Read>, Error> {
            Ok(vec![crate::evaluation::Read::new(0, r)])
        }

        fn calculation(
            self: std::sync::Arc<Self>,
            inputs: &[crate::evaluation::value::Value],
            domain: Domain,
            output: CellRegion,
            _budget: crate::evaluation::Tiling,
        ) -> Result<Option<crate::evaluation::value::Calculation>, Error> {
            let inputs = crate::evaluation::value::Calculation::references(inputs);
            let function = Function {
                code: r#"
fn independent_map(p: vec4f, position: vec2f) -> vec4f {
    return vec4f(p.rgb * 0.75, p.w);
}
"#
                .into(),
                symbol: "independent_map",
                bindings: vec![],
            };
            value::Calculation::new(
                domain,
                output,
                vec![inputs[0].request(output)?],
                value::Operation::shader_function(self.key(), function),
            )
            .map(Some)
        }
    }
    let (device, queue) = crate::evaluation::test_device();
    let data = fixture();
    let root = chain(&data, false);
    let input = root.unary_input().unwrap();
    let extra = Value::from_operation(input.domain(), Some(input.clone()), Gain);
    let changed = Value::captured(root.domain(), Some(extra), root.operation().clone());
    let budget = Tiling { tile: [13, 11] };
    let original = Plan::with_policy(
        root.clone(),
        root.domain().finite().unwrap(),
        budget,
        Policy::Composed,
    )
    .unwrap();
    let modified = Plan::with_policy(
        changed.clone(),
        changed.domain().finite().unwrap(),
        budget,
        Policy::Composed,
    )
    .unwrap();
    assert_eq!(
        original.tiles[0].fragment.work.len(),
        modified.tiles[0].fragment.work.len()
    );
    let result = execute::Executor::default()
        .run(&device, &queue, &modified, || false)
        .unwrap()
        .unwrap();
    let pixels = execute::read(&device, &queue, &result.pixels);
    let expected = scalar(&data, false)
        .into_iter()
        .map(|p| [p[0] * 0.75, p[1] * 0.75, p[2] * 0.75, p[3]])
        .collect::<Vec<_>>();
    check_pixels(&expected, &pixels);
}
