use super::CellRegion as Rect;
use super::tests::{fixture, make_plan};
use super::*;

#[test]
fn scratch_pool_replaces_oversized_storage_when_the_tile_shape_shrinks() {
    let (device, queue) = crate::evaluation::test_device();
    let node = source(Arc::new(fixture()));
    let large = make_plan(node.clone(), [41, 35]);
    let mut executor = execute::Executor::default();
    let result = executor
        .run(&device, &queue, &large, || false)
        .unwrap()
        .unwrap();
    assert!(executor.pool_bytes() > 16);
    drop(result);
    let region = Rect {
        width: 1,
        height: 1,
        ..node.domain().finite().unwrap()
    };
    let small = Plan::new(node, region, Tiling { tile: [1, 1] }).unwrap();
    let _result = executor
        .run(&device, &queue, &small, || false)
        .unwrap()
        .unwrap();
    assert_eq!(
        executor.pool_bytes(),
        16,
        "retained capacity, not only planned size"
    );
}

#[test]
fn dispatch_grid_limits_are_admitted_without_source_acquisition() {
    struct NeverRead;

    impl Source for NeverRead {
        fn domain(&self) -> Domain {
            Domain {
                bounds: Some([0, 0, 2048, 2048].into()),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }

        fn read(&self, _: Rect) -> Result<Vec<[f32; 4]>, Error> {
            panic!("admission must precede acquisition")
        }
    }
    let node = pointwise(
        source(Arc::new(NeverRead)),
        Function {
            code: r#"
fn identity(p: vec4f, xy: vec2f) -> vec4f {
    return p;
}
"#
            .into(),
            symbol: "identity",
            bindings: vec![],
        },
    );
    let plan = Plan::new(
        node.clone(),
        node.domain().finite().unwrap(),
        Tiling { tile: [2048, 2048] },
    )
    .unwrap();
    let limits = wgpu::Limits {
        max_compute_workgroups_per_dimension: 1,
        ..Default::default()
    };
    let error = execute::Executor::admit(&limits, &plan).unwrap_err();
    assert!(error.to_string().contains("dispatch"));
}
