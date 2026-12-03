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

#[test]
fn resident_linear_work_reaches_pixels_beyond_the_first_dispatch_row() {
    let (device, queue) = crate::evaluation::test_device();
    let (width, height) = (2560, 1800);
    let domain = Domain {
        bounds: Some(CellRegion::new([0, 0], [width, height])),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let root = pointwise(
        raster_input(domain),
        Function {
            code: r#"
fn mark(p: vec4f, position: vec2f) -> vec4f {
    return vec4f(position, 0.25, p.w);
}
"#
            .into(),
            symbol: "mark",
            bindings: vec![],
        },
    );
    let plan = Plan::new(
        root,
        domain.finite().unwrap(),
        Tiling {
            tile: [width, height],
        },
    )
    .unwrap();
    let prepared = Executor::default().prepare(&device, plan).unwrap();
    let input = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("large resident image"),
        size: u64::from(width) * u64::from(height) * 16,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let first_row_cells = device.limits().max_compute_workgroups_per_dimension * 64;
    assert!(
        first_row_cells < width * height,
        "fixture must cross the device's one-dimensional dispatch limit"
    );
    let indices = [0, first_row_cells - 1, first_row_cells, width * height - 1];
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("dispatch boundary probes"),
        size: 64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    prepared.encode(&device, &mut encoder, &input).unwrap();
    for (probe, index) in indices.into_iter().enumerate() {
        encoder.copy_buffer_to_buffer(
            &input,
            u64::from(index) * 16,
            &output,
            probe as u64 * 16,
            16,
        );
    }
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    output
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            sender.send(result).unwrap()
        });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    receiver
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap()
        .unwrap();
    let mapped = output.slice(..).get_mapped_range().unwrap();
    let pixels: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
    for (pixel, index) in pixels.iter().zip(indices) {
        assert_eq!(
            *pixel,
            [
                (index % width) as f32 + 0.5,
                (index / width) as f32 + 0.5,
                0.25,
                0.
            ],
            "dispatch probe at cell {index}"
        );
    }
}

#[test]
fn executor_distinguishes_invalid_dispatch_and_buffer_capability_from_resource_limits() {
    let (device, _) = crate::evaluation::test_device();
    let region: CellRegion = [0, 0, 1, 1].into();
    let domain = Domain {
        bounds: Some(region),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let mut fragment = Fragment::default();
    let output = fragment.image(domain, region);
    fragment.compute(
        "unused code",
        "unused",
        vec![(0, Binding::Write(output.resource))],
        1,
    );
    let mut plan = Plan::from_work(fragment, output).unwrap();
    Executor::admit(&device.limits(), &plan).unwrap();
    let no_dispatch = wgpu::Limits {
        max_compute_workgroups_per_dimension: 0,
        ..device.limits()
    };
    assert!(matches!(
        Executor::admit(&no_dispatch, &plan),
        Err(Error::EvaluationLimit(
            "evaluation dispatch exceeds GPU limits"
        ))
    ));
    let Work::Compute { groups, .. } = &mut plan.tiles[0].fragment.work[0] else {
        unreachable!()
    };
    groups[0] = 0;
    assert_eq!(
        Executor::admit(&device.limits(), &plan),
        Err(Error::InvalidParameter(
            "evaluation dispatch exceeds GPU limits"
        ))
    );
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mut fragment = Fragment::default();
    let input = fragment.resource(Storage::ResidentBuffer(ImageValue::new(buffer)));
    let output = fragment.image(domain, region);
    fragment.compute(
        "unused code",
        "unused",
        vec![
            (0, Binding::Read(input)),
            (1, Binding::Write(output.resource)),
        ],
        1,
    );
    let plan = Plan::from_work(fragment, output).unwrap();
    assert_eq!(
        Executor::admit(&device.limits(), &plan),
        Err(Error::InvalidParameter(
            "evaluation resource exceeds GPU limits"
        ))
    );
}
