use super::*;
use crate::evaluation::test_support::{block_mean, shift_cells};
use std::sync::atomic::{AtomicUsize, Ordering};
use wgpu::util::DeviceExt;

#[derive(Clone)]
struct Pixels {
    named: bool,
    values: Vec<[f32; 4]>,
    reads: Arc<AtomicUsize>,
}
impl Pixels {
    fn new(named: bool) -> Self {
        Self {
            named,
            values: vec![[1., 0.5, -1., 1.], [2., 1., -2., 2.]],
            reads: Default::default(),
        }
    }
}
impl Source for Pixels {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([7, 3, 2, 1].into()),
            grid: Grid::axis_aligned([0.25, -2.], [0.5, 1.25]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        self.named.then(|| {
            RetainedKey::new(
                self.values
                    .iter()
                    .map(|v| v.map(f32::to_bits))
                    .collect::<Vec<_>>(),
            )
        })
    }
    fn read(&self, r: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        assert!(self.domain().finite().unwrap().contains_region(r));
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(self.values[(r.x - 7) as usize..(r.right() - 7) as usize].to_vec())
    }
}
fn square(input: Value) -> Value {
    pointwise(
        input,
        Function::new(
            "fn supplied_square(p:vec4f,position:vec2f)->vec4f {return vec4f(p.rgb*p.rgb,p.a);}",
            "supplied_square",
        ),
    )
}
fn extend(input: Value, output: Domain) -> Value {
    shift_cells(input, output, [0; 2])
}
fn request(context: &Context, root: Value) -> Evaluation {
    let domain = root.domain();
    context
        .request(
            root,
            Region {
                bounds: domain.finite().unwrap(),
                grid: domain.grid,
            },
            Tiling {
                tile: [
                    domain.finite().unwrap().width,
                    domain.finite().unwrap().height,
                ],
            },
        )
        .unwrap()
}
fn buffer(device: &wgpu::Device, values: &[[f32; 4]]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("explicit calculated input"),
        contents: bytemuck::cast_slice(values),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    })
}

#[test]
fn drawable_recording_uses_resident_arguments_but_rejects_work_requiring_a_worker() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let data = Pixels::new(false);
    let value = source(Arc::new(data.clone()));
    let supplied = SuppliedImage::resident_buffer(
        value.clone(),
        value.domain().finite().unwrap(),
        buffer(&device, &data.values),
    )
    .unwrap();

    let cpu = crate::streamed_values::cpu_boundary(value.clone());
    assert!(matches!(
        context.record_image(request(&context, cpu), vec![supplied.clone()]),
        Err(Error::InvalidParameter(_))
    ));
    let root = square(value);
    assert!(
        context
            .record_image(request(&context, root.clone()), Vec::new())
            .is_err()
    );
    let recorded = context
        .record_image(request(&context, root), vec![supplied])
        .unwrap();
    recorded.submit(&queue, |_| Ok(()), || || {}).unwrap();
    assert_eq!(
        execute::read(&device, &queue, recorded.buffer()),
        [[1., 0.25, 1., 1.], [4., 1., 4., 2.]]
    );
    assert_eq!(data.reads.load(Ordering::Relaxed), 0);
}

#[test]
fn supplied_and_cached_parts_can_jointly_supply_a_recorded_input() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let data = Pixels::new(true);
    let input = value::pointwise(
        source(Arc::new(data.clone())),
        value::Operation::new(
            "named square",
            (),
            "fn pixel(p:vec2i,at:vec2f,a:vec4f)->vec4f {return vec4f(a.rgb*a.rgb,a.w);}",
            "pixel",
            value::Access::Pointwise,
        ),
    )
    .unwrap();
    let left = CellRegion::new([7, 3], [1, 1]);
    let right = CellRegion::new([8, 3], [1, 1]);
    let evaluation = context
        .request(
            input.clone(),
            Region {
                bounds: left,
                grid: input.domain().grid,
            },
            Tiling { tile: [1, 1] },
        )
        .unwrap();
    let cached = pollster::block_on(
        context
            .materialize(
                &queue,
                &context.materializations(),
                evaluation,
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let reads = data.reads.load(Ordering::Relaxed);
    let supplied =
        SuppliedImage::resident_buffer(input.clone(), right, buffer(&device, &[[4., 1., 4., 2.]]))
            .unwrap();
    let root = square(input);
    assert!(
        context
            .record_image(request(&context, root.clone()), Vec::new())
            .is_err()
    );
    let recorded = context
        .record_image(request(&context, root), vec![supplied])
        .unwrap();
    drop(cached);
    recorded.submit(&queue, |_| Ok(()), || || {}).unwrap();
    assert_eq!(
        execute::read(&device, &queue, recorded.buffer()),
        [[1., 0.0625, 1., 1.], [16., 1., 16., 2.]]
    );
    assert_eq!(data.reads.load(Ordering::Relaxed), reads);
}

#[test]
fn borrowed_external_pixels_reject_aliased_encoding_but_allow_a_separate_output() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let data = Pixels::new(false);
    let root = square(borrowed_input(data.domain()));
    let recorded = context
        .record(
            request(&context, root),
            context.materializations(),
            Vec::new(),
        )
        .unwrap();
    let input = buffer(&device, &data.values);
    let mut encoder = device.create_command_encoder(&Default::default());
    assert!(matches!(
        recorded.encode_into(&device, &mut encoder, &input, &input),
        Err(Error::InvalidParameter(_))
    ));
    let destination = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: input.size(),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    recorded
        .encode_into(&device, &mut encoder, &input, &destination)
        .unwrap();
    context.submit(&queue, encoder, || false).unwrap().unwrap();
    assert_eq!(execute::read(&device, &queue, &input), data.values);
    assert_eq!(
        execute::read(&device, &queue, &destination),
        [[1., 0.25, 1., 1.], [4., 1., 4., 2.]]
    );
}

#[test]
fn recorded_arguments_keep_the_complete_unnamed_calculation_and_own_values_without_retention() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let scope = context.test_materializations(false);
    let data = Pixels::new(false);
    let first_square = square(source(Arc::new(data.clone())));
    assert!(
        first_square.identity().is_none(),
        "exercise an actual unnamed definition, not a memoized key"
    );
    assert!(
        !first_square.inputs().is_empty(),
        "supplying its value must not replace its upstream definition"
    );
    let input = SuppliedImage::from_buffer(
        first_square.clone(),
        first_square.domain().finite().unwrap(),
        buffer(&device, &[[1., 0.25, 1., 9.], [4., 1., 4., 10.]]).into(),
    )
    .unwrap();
    assert!(input.definition.same_definition(&first_square));
    assert!(!input.definition.inputs().is_empty());
    assert!(input.definition.source().is_none());
    let weak = Arc::downgrade(&input.image);
    let domain = first_square.domain();
    let root = block_mean(
        square(first_square.clone()),
        Domain {
            bounds: Some([0, 0, 1, 1].into()),
            grid: Grid::axis_aligned(domain.point([7., 3.]), [1., 1.25]),
        },
        [2, 1],
    );
    assert!(
        context
            .record(request(&context, root.clone()), scope.clone(), Vec::new())
            .is_err(),
        "control must need source acquisition without the supplied value"
    );
    let recorded = context
        .record(request(&context, root), scope.clone(), vec![input])
        .unwrap();
    scope.clear();
    drop(first_square);
    assert!(
        weak.upgrade().is_some(),
        "recorded consumers own required storage independently of optional retention"
    );
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    recorded
        .encode_result(&device, &mut encoder, &output)
        .unwrap();
    context.submit(&queue, encoder, || false).unwrap().unwrap();
    let actual = execute::read(&device, &queue, &output);
    assert_eq!(
        actual,
        vec![[8.5, 0.53125, 8.5, 11.]],
        "square after supplied square, then mean: do not square after averaging or reapply the first operation"
    );
    assert_eq!(data.reads.load(Ordering::Relaxed), 0);
    assert_eq!(context.retained_bytes(), 0);
    drop(recorded);
    assert!(
        weak.upgrade().is_none(),
        "no hidden strong retention after the consumer leaves"
    );
}

#[test]
fn supplied_coverage_requires_the_actual_value_and_its_signed_storage_extent() {
    let (device, _) = crate::evaluation::test_device();
    let data = Pixels::new(true);
    let domain = Domain {
        bounds: None,
        ..data.domain()
    };
    let calculation = || extend(source(Arc::new(data.clone())), domain);
    let definition = calculation();
    assert!(definition.identity().is_some());
    let region = CellRegion::new([-3, -2], [2, 1]);
    let supplied = SuppliedImage::from_buffer(
        definition.clone(),
        region,
        buffer(&device, &[[1., 0.5, -1., 1.]; 2]).into(),
    )
    .unwrap();
    assert!(supplied.covers(&definition, region));
    assert!(supplied.covers(calculation(), CellRegion::new([-2, -2], [1, 1])));
    for outside in [
        CellRegion::new([-2, -2], [2, 1]),
        CellRegion::new([-3, -3], [2, 1]),
        CellRegion::new([-4, -2], [3, 1]),
    ] {
        assert!(!supplied.covers(&definition, outside));
    }
    let mut other = data.clone();
    other.values[0][0] = 3.;
    let different_value = extend(source(Arc::new(other)), domain);
    assert!(!supplied.covers(&different_value, region));
    let different_grid = extend(
        source(Arc::new(data.clone())),
        Domain {
            grid: Grid::axis_aligned([0.25, -2.], [1., 1.25]),
            ..domain
        },
    );
    assert!(!supplied.covers(&different_grid, region));
    let mut unnamed = data;
    unnamed.named = false;
    let unnamed = extend(source(Arc::new(unnamed)), domain);
    assert!(unnamed.identity().is_none());
    assert!(!supplied.covers(&unnamed, region));
}

#[test]
fn stored_values_match_reauthored_operations_above_the_same_opaque_argument() {
    let (device, _) = crate::evaluation::test_device();
    let data = Pixels::new(false);
    let argument = source(Arc::new(data.clone()));
    let domain = Domain {
        bounds: None,
        ..argument.domain()
    };
    let definition = extend(argument.clone(), domain);
    let reauthored = extend(argument, domain);
    assert!(!definition.same_capture(&reauthored));
    assert!(definition.identity().is_none() && reauthored.identity().is_none());
    let region = data.domain().finite().unwrap();
    let supplied =
        SuppliedImage::from_buffer(definition, region, buffer(&device, &data.values).into())
            .unwrap();
    assert!(
        supplied.covers(&reauthored, region),
        "a new operation wrapper does not change its actual calculation"
    );
    let independent_argument = extend(source(Arc::new(data)), domain);
    assert!(
        !supplied.covers(&independent_argument, region),
        "equal fixture bytes do not identify an independent opaque argument"
    );
    assert!(
        !supplied.covers(square(reauthored), region),
        "an added anonymous calculation still needs its own value"
    );
}

#[test]
fn materialized_consumers_recycle_scratch_without_overwriting_a_supplied_value() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let data = Pixels::new(false);
    let definition = source(Arc::new(data.clone()));
    let pixels = buffer(&device, &data.values);
    let supplied = SuppliedImage::from_buffer(
        definition.clone(),
        definition.domain().finite().unwrap(),
        pixels.clone().into(),
    )
    .unwrap();
    let double = |input| {
        value::pointwise(input,value::Operation::new("double supplied pixels",(),"fn double(p:vec2i,at:vec2f,pixel:vec4f)->vec4f{return vec4f(pixel.rgb*2.0,pixel.a);}","double",value::Access::Pointwise)).unwrap()
    };
    let root = double(double(definition));
    let recorded = context
        .record(
            request(&context, root).with_policy(Policy::Materialized),
            context.test_materializations(false),
            vec![supplied],
        )
        .unwrap();
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 32,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    recorded
        .encode_result(&device, &mut encoder, &output)
        .unwrap();
    context.submit(&queue, encoder, || false).unwrap().unwrap();
    assert_eq!(
        execute::read(&device, &queue, &output),
        vec![[4., 2., -4., 1.], [8., 4., -8., 2.]]
    );
    assert_eq!(execute::read(&device, &queue, &pixels), data.values);
    assert_eq!(data.reads.load(Ordering::Relaxed), 0);
}

#[test]
fn supplied_values_reject_another_definition_and_malformed_storage() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let scope = context.test_materializations(false);
    let data = Pixels::new(true);
    let definition = source(Arc::new(data.clone()));
    let value = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                request(&context, definition.clone()),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let before = data.reads.load(Ordering::Relaxed);
    let mut other = data.clone();
    other.values[0][0] = 3.;
    let other = source(Arc::new(other));
    assert!(matches!(
        SuppliedImage::from_buffer(
            other.clone(),
            other.domain().finite().unwrap(),
            BufferImage::Produced(value.clone())
        ),
        Err(Error::InvalidParameter(
            "supplied storage belongs to a different image value"
        ))
    ));
    assert!(
        SuppliedImage::from_buffer(
            definition.clone(),
            definition.domain().finite().unwrap(),
            BufferImage::Produced(value)
        )
        .is_ok(),
        "the same value must remain usable with zero retention"
    );
    assert!(matches!(
        SuppliedImage::from_buffer(
            definition.clone(),
            definition.domain().finite().unwrap(),
            buffer(&device, &[[1.; 4]]).into()
        ),
        Err(Error::InvalidParameter(
            "materialized storage differs from its declared layout"
        ))
    ));
    let unreadable = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 32,
        usage: wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    assert!(matches!(
        SuppliedImage::from_buffer(
            definition.clone(),
            definition.domain().finite().unwrap(),
            unreadable.into()
        ),
        Err(Error::InvalidParameter(
            "materialized storage differs from its declared layout"
        ))
    ));
    assert_eq!(
        data.reads.load(Ordering::Relaxed),
        before,
        "argument validation must not acquire samples"
    );
}
