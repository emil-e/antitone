//! Planner guarantees independent of an image consumer.

use super::test_support::block_mean;
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Unreadable(Domain);
impl Source for Unreadable {
    fn domain(&self) -> Domain {
        self.0
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("unreadable planning source"))
    }

    fn read(&self, _: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        panic!("planning must not acquire original pixels")
    }
}

fn domain(size: [u32; 2], step: [f64; 2]) -> Domain {
    Domain {
        bounds: Some(CellRegion::new([0; 2], size)),
        grid: Grid::axis_aligned([0.; 2], step),
    }
}

struct LazyGroup(Arc<AtomicUsize>);
impl Operation for LazyGroup {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("lazy planning group"))
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        self.0.fetch_add(1, Ordering::Relaxed);
        let input = value::Calculation::input(inputs[0].request(output)?);
        value::Calculation::new(domain, output, vec![input], increment()).map(Some)
    }
}

fn increment() -> value::Operation {
    value::Operation::new(
        "planning increment",
        (),
        "fn increment(p:vec2i, at:vec2f, v:vec4f)->vec4f { return vec4f(v.rgb+1.0, v.w); }",
        "increment",
        value::Access::Pointwise,
    )
}

#[test]
fn oversized_gpu_unit_addressing_rejects_before_calculation_description() {
    let domain = domain([65_536; 2], [1.; 2]);
    let region = domain.finite().unwrap();
    let descriptions = Arc::new(AtomicUsize::new(0));
    let root = Value::from_operation(
        domain,
        [source(Arc::new(Unreadable(domain)))],
        LazyGroup(descriptions.clone()),
    );
    let result = unit::plan(&root, region, Tiling { tile: [65_536; 2] });
    assert!(matches!(
        result,
        Err(Error::InvalidParameter(
            "evaluation raster exceeds GPU cell addressing"
        ))
    ));
    assert_eq!(descriptions.load(Ordering::Relaxed), 0);
}

#[test]
fn an_oversized_phase_read_rejects_even_when_the_output_and_state_fit() {
    let input = source(Arc::new(Unreadable(domain([512; 2], [1.; 2]))));
    let root = block_mean(input, domain([64; 2], [8.; 2]), [8; 2]);
    let region = root.domain().finite().unwrap();
    let tiling = Tiling { tile: [64; 2] };
    let limits = wgpu::Limits {
        max_storage_buffer_binding_size: 1 << 20,
        ..wgpu::Limits::default()
    };
    let mut unit = unit::plan(&root, region, tiling).unwrap();
    let UnitWork::Gpu(work) = &mut unit.work else {
        panic!("the witness must use a GPU read");
    };
    let reads: Vec<_> = work
        .phases
        .by_ref()
        .map(Result::unwrap)
        .flat_map(|phase| phase.reads)
        .map(|read| read.region)
        .collect();
    assert_eq!(reads, [CellRegion::new([0; 2], [512; 2])]);
    let maximum = limits.max_storage_buffer_binding_size;
    assert!(work.state.iter().all(|bytes| *bytes <= maximum));
    assert!(u64::from(region.width) * u64::from(region.height) * 16 <= maximum);
    assert!(matches!(
        unit::plan(&root, region, tiling)
            .unwrap()
            .admit_for(&limits),
        Err(Error::EvaluationLimit(
            "GPU unit exceeds device storage limits"
        ))
    ));
    unit::plan(&root, region, tiling)
        .unwrap()
        .admit_for(&wgpu::Limits::default())
        .unwrap();
}

#[test]
fn a_large_request_captures_output_without_describing_its_calculations() {
    let input = source(Arc::new(Unreadable(domain([8192, 6144], [1.; 2]))));
    let domain = domain([1024; 2], [8., 6.]);
    let region = domain.finite().unwrap();
    let inner = block_mean(input, domain, [8, 6]);
    let descriptions = Arc::new(AtomicUsize::new(0));
    let root = Value::from_operation(domain, [inner], LazyGroup(descriptions.clone()));
    let tiling = Tiling { tile: [1024; 2] };
    let (((job, output), calculations), definitions) = value::testing::observe(0, || {
        value::testing::observe_calculations(0, || {
            (
                Job::new(root.clone(), region, tiling).unwrap(),
                root.output(region).unwrap(),
            )
        })
    });
    assert_eq!(
        (
            definitions,
            calculations,
            descriptions.load(Ordering::Relaxed)
        ),
        (0, 0, 0)
    );
    assert_eq!(job.region(), region);
    assert_eq!(output.domain, domain);
    assert_eq!(output.region, region);
    assert!(output.identity().is_some());
    assert_eq!(output.identity(), job.image().identity());

    let cell = CellRegion::new([0; 2], [1; 2]);
    unit::calculation(&root, cell, Tiling { tile: [1; 2] }).unwrap();
    assert_eq!(descriptions.load(Ordering::Relaxed), 1);
}

#[test]
fn an_oversized_authored_expression_never_builds_more_than_a_unit_of_instructions() {
    let domain = domain([1; 2], [1.; 2]);
    let region = domain.finite().unwrap();
    let tiling = Tiling { tile: [1; 2] };
    let operation = increment();
    let mut root = source(Arc::new(Unreadable(domain)))
        .request(region)
        .unwrap();
    for steps in 1..=value::MAX_UNIT_VALUES + 1 {
        root = Value::new(domain, region, vec![root], operation.clone()).unwrap();
        if steps == 16 {
            let (result, instructions) = value::testing::observe_calculations(steps, || {
                unit::calculation(&root, region, tiling)
            });
            assert!(result.is_ok());
            assert_eq!(instructions, steps);
        }
    }
    let (result, instructions) =
        value::testing::observe_calculations(value::MAX_UNIT_VALUES, || {
            unit::calculation(&root, region, tiling)
        });
    assert!(matches!(
        result,
        Err(Error::EvaluationLimit(
            "calculation exceeds the unit graph capacity"
        ))
    ));
    assert!(instructions <= value::MAX_UNIT_VALUES);
}
