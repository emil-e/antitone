use super::CellRegion as Rect;
use super::tests::{fixture, make_plan, make_plan_with_policy};
use super::*;
use crate::evaluation::numeric_fixture::NumericKey;

#[test]
fn independent_code_reference_can_be_composed_and_replaced_without_planner_changes() {
    let (device, queue) = crate::evaluation::test_device();
    let data = fixture();
    let graded = pointwise(
        source(Arc::new(data)),
        Function::new(
            "fn base(p: vec4f, position: vec2f) -> vec4f {
                return vec4f(p.rgb * 2.0 - 0.125, p.w);
            }",
            "base",
        ),
    );
    let original = make_plan_with_policy(graded.clone(), [27, 23], Policy::Composed);
    let mut executor = execute::Executor::default();
    let base = executor
        .run(&device, &queue, &original, || false)
        .unwrap()
        .unwrap();
    let base = execute::read(&device, &queue, &base.pixels);
    for gain in [0.75f32, 1.25] {
        let function = Function {
            code: format!(
                r#"
fn experiment_gain(p: vec4f, position: vec2f) -> vec4f {{
    return vec4f(p.rgb * {gain}, p.w);
}}
"#
            )
            .into(),
            symbol: "experiment_gain",
            bindings: vec![],
        };
        let candidate = make_plan_with_policy(
            value::pointwise(
                graded.clone(),
                value::Operation::pointwise_function("gain witness", NumericKey(gain), function),
            )
            .unwrap(),
            [27, 23],
            Policy::Composed,
        );
        assert_eq!(
            candidate.tiles[0].fragment.work.len(),
            original.tiles[0].fragment.work.len(),
            "new compatible shader functions do not create another pass"
        );
        let result = executor
            .run(&device, &queue, &candidate, || false)
            .unwrap()
            .unwrap();
        let actual = execute::read(&device, &queue, &result.pixels);
        assert_eq!(base.len(), actual.len());
        for (before, after) in base.iter().zip(actual) {
            for c in 0..3 {
                let expected = f64::from(before[c]) * f64::from(gain);
                assert!((f64::from(after[c]) - expected).abs() < 2e-5);
            }
            assert_eq!(before[3], after[3]);
        }
    }
}

#[test]
fn pure_planning_validates_tile_shapes_domains_and_device_storage() {
    let data = fixture();
    let root = source(Arc::new(data));
    let plan = Plan::new(
        root.clone(),
        root.domain().finite().unwrap(),
        Tiling { tile: [16, 16] },
    )
    .unwrap();
    let limits = wgpu::Limits {
        max_storage_buffer_binding_size: 64,
        ..Default::default()
    };
    assert!(matches!(
        Executor::admit(&limits, &plan),
        Err(Error::EvaluationLimit(_))
    ));
    assert!(
        Plan::new(
            root.clone(),
            root.domain().finite().unwrap(),
            Tiling { tile: [0, 16] }
        )
        .is_err()
    );
    let exterior = Rect {
        x: 0,
        y: 0,
        width: 16,
        height: 16,
    };
    assert!(Plan::new(root, exterior, Tiling { tile: [16, 16] }).is_err());
}

#[test]
fn cancellation_at_submission_does_not_read_or_submit_another_source_tile() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct Counted {
        source: super::tests::Authored,
        reads: Arc<AtomicUsize>,
    }

    impl Source for Counted {
        fn domain(&self) -> Domain {
            self.source.domain()
        }

        fn read(&self, region: Rect) -> Result<Vec<[f32; 4]>, Error> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            self.source.read(region)
        }
    }
    let (device, queue) = crate::evaluation::test_device();
    let reads = Arc::new(AtomicUsize::new(0));
    let node = source(Arc::new(Counted {
        source: fixture(),
        reads: reads.clone(),
    }));
    let plan = make_plan(node, [16, 16]);
    let gate = queue.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let (changed, submissions) = (stop.clone(), Arc::new(AtomicUsize::new(0)));
    let observed = submissions.clone();
    let _submissions_observation = gate.observe_submissions(move || {
        observed.fetch_add(1, Ordering::Relaxed);
        changed.store(true, Ordering::Relaxed);
    });
    let mut executor = execute::Executor::default();
    assert!(
        executor
            .run(&device, &queue, &plan, || stop.load(Ordering::Relaxed))
            .unwrap()
            .is_none()
    );
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    assert_eq!(submissions.load(Ordering::Relaxed), 1);
    assert!(
        executor
            .run(&device, &queue, &plan, || true)
            .unwrap()
            .is_none()
    );
    assert_eq!(reads.load(Ordering::Relaxed), 1);
}

#[test]
fn fragment_scheduling_rejects_undeclared_production_before_any_gpu_work() {
    let domain = fixture().domain();
    let region = domain.finite().unwrap();
    let mut fragment = Fragment::default();
    let output = fragment.image(domain, region);
    let uninitialized = fragment.image(domain, region);
    fragment.compute(
        "unused shader code",
        "main",
        vec![
            (0, Binding::Read(uninitialized.resource)),
            (1, Binding::Write(output.resource)),
        ],
        output.cells(),
    );
    let error = Plan::from_work(fragment, output).err().unwrap();
    assert!(error.to_string().contains("uninitialized"));
}

#[test]
fn borrowed_storage_is_reusable_only_with_explicit_write_permission() {
    let domain = Domain {
        bounds: Some([0, 0, 16, 16].into()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let region = domain.finite().unwrap();
    let bytes = u64::from(region.width) * u64::from(region.height) * 16;
    for writable in [false, true] {
        let mut fragment = Fragment::default();
        let borrowed = fragment.resource(Storage::Input {
            slot: 0,
            bytes,
            writable,
        });
        let temporary = fragment.image(domain, region);
        let output = fragment.image(domain, region);
        for (source, target) in [
            (borrowed, temporary.resource),
            (temporary.resource, output.resource),
        ] {
            fragment.work.push(Work::Copy {
                source,
                target,
                source_offset: 0,
                target_offset: 0,
                bytes,
            });
        }
        let tile = plan::schedule(fragment, output).unwrap();
        assert_eq!(
            tile.assignment[borrowed.0] == tile.assignment[tile.result.resource.0],
            writable,
            "a retired borrowed allocation is writable scratch only with explicit permission"
        );
        assert_ne!(
            tile.assignment[temporary.resource.0], tile.assignment[tile.result.resource.0],
            "the input of the last copy is still live during that copy"
        );
    }
}
