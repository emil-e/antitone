use super::*;

mod planning;
use crate::evaluation::numeric_fixture::NumericKey;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Pixels(Arc<AtomicUsize>);
impl Source for Pixels {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([0, 0, 8, 4].into()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("prepared coordinates"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| [x as f32, y as f32, -2., 8.]))
            .collect())
    }
}
fn request(context: &Context, root: Value) -> Demand {
    retained_request(context, root).without_retention()
}

fn retained_request(context: &Context, root: Value) -> Demand {
    let domain = root.domain();
    context
        .request(
            root,
            Region {
                bounds: domain.finite().unwrap(),
                grid: domain.grid,
            },
            Tiling { tile: [8, 4] },
        )
        .unwrap()
}

#[test]
fn recording_capacity_bounds_the_complete_plan() {
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let evaluation = request(&context, source(Arc::new(Pixels(reads.clone()))));
    let plan = |passes| {
        let mut fragment = Fragment::default();
        let output = fragment.image(evaluation.job.image().domain(), evaluation.job.region());
        for _ in 0..passes {
            fragment.compute(
                "@group(0) @binding(0) var<storage,read_write> output:array<vec4f>;\n                 @compute @workgroup_size(64) fn coordinates(@builtin(global_invocation_id) p:vec3u) {\n                 if p.x < 32u { output[p.x]=vec4f(f32(p.x%8u),f32(p.x/8u),-2.,8.); } }",
                "coordinates", vec![(0, Binding::Write(output.resource))], 1,
            );
        }
        Plan::from_work(fragment, output).unwrap()
    };
    assert!(
        Preparation::new(
            evaluation.clone(),
            PreparedWork::Gpu(plan(Plan::MAX_RECORDING_PASSES)),
        )
        .can_record()
    );
    let prepared = Preparation::new(
        evaluation.clone(),
        PreparedWork::Gpu(plan(Plan::MAX_RECORDING_PASSES + 1)),
    );
    assert!(
        !Preparation::new(
            evaluation.clone().with_texture(mapped_alpha(1)),
            PreparedWork::Gpu(plan(Plan::MAX_RECORDING_PASSES)),
        )
        .can_record(),
        "texture delivery also needs a pass"
    );
    assert!(!prepared.can_record());
    assert!(matches!(
        prepared.record(&context),
        Err(Error::InvalidParameter(
            "image preparation requires production before recording"
        ))
    ));
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn drawable_encoding_uses_prepared_scratch_and_only_submission_publishes() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let evaluation = request(&context, source(Arc::new(Pixels(reads.clone()))));
    let mut fragment = Fragment::default();
    let scratch = fragment.image(evaluation.image().domain(), evaluation.job.region());
    let output = fragment.image(evaluation.image().domain(), evaluation.job.region());
    fragment.compute(
        "@group(0) @binding(0) var<storage,read_write> output:array<vec4f>;
         @compute @workgroup_size(64) fn coordinates(@builtin(global_invocation_id) p:vec3u) {
         if p.x < 32u { output[p.x]=vec4f(f32(p.x%8u),f32(p.x/8u),-2.,8.); } }",
        "coordinates",
        vec![(0, Binding::Write(scratch.resource))],
        1,
    );
    fragment.compute(
        "@group(0) @binding(0) var<storage,read> input:array<vec4f>;
         @group(0) @binding(1) var<storage,read_write> output:array<vec4f>;
         @compute @workgroup_size(64) fn copy(@builtin(global_invocation_id) p:vec3u) {
         if p.x < 32u { output[p.x]=input[p.x]; } }",
        "copy",
        vec![
            (0, Binding::Read(scratch.resource)),
            (1, Binding::Write(output.resource)),
        ],
        1,
    );
    let plan = Plan::from_work(fragment, output).unwrap();
    let (recorded, preparation) = diagnostics::record(|| {
        Preparation::new(evaluation, PreparedWork::Gpu(plan))
            .record(&context)
            .unwrap()
    });
    assert!(preparation.buffer_allocations().count > 0);
    let BufferImage::Produced(image) = recorded.pixels() else {
        panic!("prepared recording owns its captured output");
    };
    let scope = context.materializations();
    let published = || scope.find_ready::<ImageLayout>(&image.identity, |_| true);
    let submissions = Arc::new(AtomicUsize::new(0));
    let observed = submissions.clone();
    let _observation = queue.observe_submissions(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    });

    let complete = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (_, encoding) = diagnostics::record(|| {
        let refusal = Error::InvalidParameter("consumer could not encode");
        assert_eq!(
            recorded.submit(&queue, |_| Err(refusal.clone()), || || {}),
            Err(refusal)
        );
        assert_eq!(submissions.load(Ordering::SeqCst), 0);
        assert!(published().is_none());
        assert!(recorded.has_pending_work());

        let signal = complete.clone();
        recorded
            .submit(
                &queue,
                |_| Ok(()),
                || move || signal.store(true, Ordering::Release),
            )
            .unwrap();
    });
    assert_eq!(
        encoding.buffer_allocations(),
        diagnostics::BufferAllocations::default(),
        "abandoning or recording a prepared result must not allocate evaluation scratch"
    );
    assert_eq!(submissions.load(Ordering::SeqCst), 1);
    assert!(!recorded.has_pending_work());
    assert!(Arc::ptr_eq(&published().unwrap().image, &image.image));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(complete.load(Ordering::Acquire));
    assert_eq!(
        read_buffer(&device, &queue, recorded.buffer()),
        (0..32)
            .map(|i| [(i % 8) as f32, (i / 8) as f32, -2., 8.])
            .collect::<Vec<_>>()
    );
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}

#[test]
fn submitted_resident_draws_respect_result_retention_and_compete_only_once() {
    let (device, queue) = crate::evaluation::test_device();
    let bytes = 8 * 4 * 16;
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: bytes,
        },
    );
    let input = source(Arc::new(Pixels(Arc::default())));
    let _resident = context
        .request_image_on_worker(request(&context, input.clone()), &queue, || false)
        .unwrap();
    let draw = |evaluation| {
        let image = context.record_image(evaluation, vec![]).unwrap();
        assert!(image.has_pending_work());
        image
    };
    let submit = |image: &RecordedImage| image.submit(&queue, |_| Ok(()), || || {}).unwrap();

    let transient = draw(request(&context, shifted(input.clone(), 1.)));
    submit(&transient);
    drop(transient);
    assert_eq!(context.retained_bytes(), 0);

    let first = draw(retained_request(&context, shifted(input.clone(), 2.)));
    assert_eq!(context.retained_bytes(), 0);
    submit(&first);
    assert_eq!(context.retained_bytes(), bytes);

    let second = draw(retained_request(&context, shifted(input, 3.)));
    submit(&second);
    let BufferImage::Produced(result) = second.pixels() else {
        panic!("expected a named result");
    };
    let retained = Arc::downgrade(&result.image);
    drop(second);
    submit(&first);
    assert!(
        retained.upgrade().is_some(),
        "redrawing a live image must not evict its replacement"
    );
    assert_eq!(context.retained_bytes(), bytes);

    context.set_retention_limit(2 * bytes);
    submit(&first);
    drop(first);
    assert_eq!(context.retained_bytes(), 2 * bytes);
    context.set_retention_limit(0);
    assert!(retained.upgrade().is_none());
}

#[test]
fn independent_preparations_join_the_same_pending_image() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let root = shifted(source(Arc::new(Pixels(reads.clone()))), 3.);
    let first = context
        .prepare_image(request(&context, root.clone()))
        .unwrap();
    let second = context.prepare_image(request(&context, root)).unwrap();
    let first = context
        .produce_images(&queue, vec![first])
        .unwrap()
        .remove(0);
    let second = context
        .produce_images(&queue, vec![second])
        .unwrap()
        .remove(0);
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    let (first, second) = pollster::block_on(futures_util::future::join(first, second));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert!(Arc::ptr_eq(&first.image, &second.image));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(context.retained_bytes(), 0);
}

struct UndeclaredReads;
impl Operation for UndeclaredReads {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("undeclared prepared reads"))
    }
    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        budget: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        Arc::new(Sum).calculation(inputs, domain, output, budget)
    }
}

#[test]
fn incomplete_read_descriptions_use_ordinary_preparation() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let input = source(Arc::new(Pixels(reads.clone())));
    let root = Value::from_operation(input.domain(), [input.clone(), input], UndeclaredReads);
    let evaluation = request(&context, root.clone());
    let prepared = context.prepare_image(evaluation).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    let image = pollster::block_on(
        context
            .produce_images(&queue, vec![prepared])
            .unwrap()
            .remove(0),
    )
    .unwrap();
    let pixels = super::super::super::execute::read(&device, &queue, image.as_buffer().unwrap());
    assert_eq!(pixels[0], [0., 0., -4., 8.]);
    assert_eq!(pixels[31], [14., 6., -4., 8.]);
    assert_eq!(context.retained_bytes(), 0);
}

struct SeparatePixels {
    reads: Arc<AtomicUsize>,
    identity: usize,
}
impl Source for SeparatePixels {
    fn domain(&self) -> Domain {
        Pixels(self.reads.clone()).domain()
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "separate prepared pixels",
            self.identity,
        )))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        Pixels(self.reads.clone()).read(region)
    }
}

struct Sum;
impl Operation for Sum {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("prepared sum"))
    }
    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, output), Read::new(1, output)])
    }
    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        let inputs = value::Calculation::references(inputs);
        let operation = value::Operation::new(
            "prepared sum",
            (),
            "fn pixel(p:vec2i,position:vec2f,a:vec4f,b:vec4f)->vec4f { return vec4f(a.rgb+b.rgb,a.w); }",
            "pixel",
            value::Access::Pointwise,
        );
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?, inputs[1].request(output)?],
            operation,
        )
        .map(Some)
    }
}

#[test]
fn either_parallel_failure_retires_the_sibling_and_reports_the_cause() {
    use std::{
        sync::Barrier,
        time::{Duration, Instant},
    };
    for failing in [0, 1] {
        let entered = Barrier::new(2);
        let retired = AtomicUsize::new(0);
        let result = produce_pair(
            0,
            1,
            || false,
            |index, cancelled| {
                entered.wait();
                if index == failing {
                    return Err(Error::EvaluationLimit("failed member"));
                }
                let start = Instant::now();
                while !cancelled() {
                    assert!(start.elapsed() < Duration::from_secs(5));
                    std::thread::yield_now();
                }
                retired.fetch_add(1, Ordering::Relaxed);
                Err::<(), _>(Error::Cancelled)
            },
        );
        assert!(matches!(
            result,
            Err(Error::EvaluationLimit("failed member"))
        ));
        assert_eq!(retired.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn pending_batch_does_not_start_early_or_submit_only_the_resident_member() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let source = |identity, reads: &Arc<AtomicUsize>| {
        super::source(Arc::new(SeparatePixels {
            reads: reads.clone(),
            identity,
        }))
    };
    let warm_reads = Arc::new(AtomicUsize::new(0));
    let cold_reads = Arc::new(AtomicUsize::new(0));
    let warm = source(0, &warm_reads);
    let cold = source(1, &cold_reads);
    let _input = context
        .request_image_on_worker(request(&context, warm.clone()), &queue, || false)
        .unwrap();
    let warm = request(&context, shifted(warm, 3.));
    let cold = request(&context, shifted(cold, 7.));
    use futures_util::FutureExt;
    let mut first = Box::pin(context.request_images(&queue, vec![warm.clone()]));
    let before = context.programs.len();
    assert!(first.as_mut().now_or_never().is_none());
    assert_eq!(context.programs.len(), before);
    let concurrent = context.request_images(&queue, vec![warm.clone()]);
    let (recorded, concurrent) = pollster::block_on(futures_util::future::join(first, concurrent));
    for batch in [recorded.unwrap(), concurrent.unwrap()] {
        let pixels = read_buffer(&device, &queue, batch[0].buffer());
        assert_eq!(pixels[0], [3., 0., -2., 8.]);
    }
    let control = context
        .request_images(&queue, vec![warm.clone()])
        .now_or_never()
        .expect("compiled inputs submit immediately")
        .unwrap();
    assert!(control[0].texture().is_none());
    assert_eq!(
        read_buffer(&device, &queue, control[0].buffer())[31],
        [10., 3., -2., 8.]
    );
    drop(control);

    let no_partial_submission = queue.observe_submissions(|| panic!("submitted a partial batch"));
    let mapped = cold.clone().with_texture(mapped_alpha(5));
    // Exercise both a production miss with warm programs and a cold attachment.
    for missing in [cold, mapped.clone()] {
        let _hold = worker::testing::pause();
        let before = context.materializations().len();
        let programs = context.compiled_program_count();
        let mut batch = Box::pin(context.request_images(&queue, vec![warm.clone(), missing]));
        assert!(batch.as_mut().now_or_never().is_none());
        assert_eq!(
            context.materializations().len(),
            before,
            "reserved a missing image"
        );
        assert_eq!(context.compiled_program_count(), programs);
    }
    assert_eq!(warm_reads.load(Ordering::SeqCst), 1);
    assert_eq!(cold_reads.load(Ordering::SeqCst), 0);
    drop(no_partial_submission);

    let images = pollster::block_on(context.request_images(&queue, vec![warm, mapped])).unwrap();
    assert_eq!(images.len(), 2);
    assert!(images[0].texture().is_none());
    assert_eq!(first_texel(&device, &queue, &images[1]), [7., 0., -2., 5.]);
    for (image, shift) in images.iter().zip([3., 7.]) {
        let pixels = read_buffer(&device, &queue, image.buffer());
        assert_eq!(pixels[0], [shift, 0., -2., 8.]);
    }
    assert_eq!(warm_reads.load(Ordering::SeqCst), 1);
    assert_eq!(cold_reads.load(Ordering::SeqCst), 1);
}

#[test]
fn abandoning_a_partial_batch_does_not_promote_live_pixels_into_the_cache() {
    use futures_util::FutureExt;
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy::default());
    let source = |identity| {
        super::source(Arc::new(SeparatePixels {
            reads: Arc::default(),
            identity,
        }))
    };
    let warm = source(0);
    let _live = context
        .request_image_on_worker(request(&context, warm.clone()), &queue, || false)
        .unwrap();
    let before = context.retained_bytes();
    let demand = Demand::full(warm).unwrap();
    let missing = Demand::full(source(1)).unwrap();
    assert!(
        context
            .request_images(&queue, vec![demand.clone(), missing])
            .now_or_never()
            .is_none()
    );
    assert_eq!(context.retained_bytes(), before);
    context
        .request_images(&queue, vec![demand])
        .now_or_never()
        .unwrap()
        .unwrap();
    assert!(context.retained_bytes() > before);
}

fn mapped_alpha(parameter: u32) -> TextureWrite {
    TextureWrite {
        code: "fn attachment_pixel(p: vec4f, a: u32) -> vec4f { return vec4f(p.rgb, f32(a)); }",
        parameter,
    }
}

fn first_texel(
    device: &wgpu::Device,
    queue: &antitone_gpu::submission::Queue,
    image: &GpuImage,
) -> [f32; 4] {
    let texture = image.texture().unwrap();
    assert_eq!(texture.format(), wgpu::TextureFormat::Rgba32Float);
    assert_eq!([texture.width(), texture.height()], [8, 4]);
    assert!(texture.usage().contains(
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
    ));
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &output,
            layout: Default::default(),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    read_buffer(device, queue, &output)[0]
}

#[test]
fn texture_delivery_defers_cold_shaders_and_submits_warm_processing_and_mapping_together() {
    use futures_util::FutureExt;
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let input = source(Arc::new(Pixels(reads.clone())));
    let _resident = context
        .request_image_on_worker(request(&context, input.clone()), &queue, || false)
        .unwrap();
    let shifted_request = |delta| request(&context, shifted(input.clone(), delta));
    // Only the mapping shader is cold.
    drop(
        context
            .request_image_on_worker(shifted_request(1.), &queue, || false)
            .unwrap(),
    );
    let submissions = Arc::new(AtomicUsize::new(0));
    let observed = submissions.clone();
    let _observer = queue.observe_submissions(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    });
    let before = context.compiled_program_count();
    let cold = || {
        context.request_images(
            &queue,
            vec![shifted_request(2.).with_texture(mapped_alpha(1))],
        )
    };
    {
        let _hold = worker::testing::pause();
        let mut abandoned = Box::pin(cold());
        assert!(abandoned.as_mut().now_or_never().is_none());
        assert!(abandoned.as_mut().now_or_never().is_none());
    }
    assert_eq!(submissions.load(Ordering::SeqCst), 0);
    assert_eq!(context.compiled_program_count(), before);
    let mut pending = Box::pin(cold());
    assert!(pending.as_mut().now_or_never().is_none());
    assert_eq!(context.compiled_program_count(), before);
    let first = pollster::block_on(pending).unwrap().remove(0);
    assert_eq!(submissions.load(Ordering::SeqCst), 1);

    let warm = shifted_request(3.);
    let second = context
        .request_images(&queue, vec![warm.clone().with_texture(mapped_alpha(2))])
        .now_or_never()
        .expect("warm draw deferred")
        .unwrap()
        .remove(0);
    assert_eq!(submissions.load(Ordering::SeqCst), 2);
    let raw = context
        .request_images(&queue, vec![warm.clone()])
        .now_or_never()
        .unwrap()
        .unwrap()
        .remove(0);
    assert_eq!(
        raw.buffer(),
        second.buffer(),
        "submitted raw pixels are live at zero retention"
    );
    assert!(raw.texture().is_none());
    assert!(!raw.completion().in_flight());
    assert_eq!(submissions.load(Ordering::SeqCst), 2);
    let remapped = context
        .request_image_on_worker(warm.with_texture(mapped_alpha(4)), &queue, || false)
        .unwrap();
    assert_eq!(remapped.buffer(), second.buffer());
    assert_eq!(submissions.load(Ordering::SeqCst), 3);

    let completion = second.completion().wait();
    let inspect = queue.unobserved();
    assert_eq!(first_texel(&device, &inspect, &first), [2., 0., -2., 1.]);
    assert_eq!(first_texel(&device, &inspect, &second), [3., 0., -2., 2.]);
    assert_eq!(first_texel(&device, &inspect, &remapped), [3., 0., -2., 4.]);
    assert_eq!(
        read_buffer(&device, &inspect, raw.buffer())[0],
        [3., 0., -2., 8.]
    );
    assert!(!second.completion().in_flight());
    drop(second);
    assert!(completion.now_or_never().is_some());
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn cold_production_delivers_requested_textures_after_admission_and_completion_outlives_the_image() {
    use futures_util::FutureExt;
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let evaluation =
        request(&context, source(Arc::new(Pixels(reads.clone())))).with_texture(mapped_alpha(6));
    assert!(matches!(
        context.request_image_on_worker(evaluation.clone(), &queue, || true),
        Err(Error::Cancelled)
    ));
    assert!(
        context
            .request_images(&queue, vec![evaluation.clone()])
            .now_or_never()
            .is_none()
    );
    assert_eq!(reads.load(Ordering::SeqCst), 0);

    let image = pollster::block_on(context.request_images(&queue, vec![evaluation]))
        .unwrap()
        .remove(0);
    let complete = image.completion().clone();
    assert!(complete.in_flight());
    let wait = complete.wait();
    assert!(wait.clone().now_or_never().is_none());
    drop(image);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(wait.now_or_never().is_some());
    assert!(!complete.in_flight());
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[test]
fn multiple_missing_operands_execute_without_completed_source_pins() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let inputs = [0, 1].map(|identity| {
        source(Arc::new(SeparatePixels {
            reads: reads.clone(),
            identity,
        }))
    });
    let root = Value::from_operation(inputs[0].domain(), inputs.clone(), Sum);
    let evaluation = request(&context, root);
    let prepared = context.prepare_image(evaluation).unwrap();
    assert!(matches!(prepared.work, PreparedWork::Produce(_)));
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    let scope = context.materializations();
    let working = RunWorkingSet::default();
    let worker = Worker {
        context: &context,
        queue: &queue,
        scope: &scope,
        working: &working,
        cancelled: &|| false,
        progress: &|| {},
    };
    let layout = ImageLayout {
        domain: prepared.evaluation.job.image().domain(),
        region: [0, 0, 8, 4].into(),
        format: ImageFormat::Rgba32Float,
        backing: ImageBacking::Buffer,
    };
    let image = prepared.produce(&worker, layout).unwrap();
    working.finish_gpu().unwrap();
    for input in inputs {
        let output = input.output(layout.region).unwrap();
        let key = output.identity().unwrap();
        assert!(
            scope.ready::<ImageLayout>(key).is_empty(),
            "completed results do not pin source operands"
        );
    }
    let pixels = super::super::super::execute::read(&device, &queue, image.as_buffer().unwrap());
    assert_eq!(pixels[0], [0., 0., -4., 8.]);
    assert_eq!(pixels[31], [14., 6., -4., 8.]);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert_eq!(context.retained_bytes(), 0);
}

fn shifted(source: Value, delta: f32) -> Value {
    let operation = value::Operation::new(
        "prepared shift",
        NumericKey(delta),
        "struct Parameters { delta:vec4f } fn pixel(p:vec2i,position:vec2f,a:vec4f,v:Parameters)->vec4f { return vec4f(a.rgb+v.delta.xyz,a.w); }",
        "pixel",
        value::Access::Pointwise,
    )
    .with_uniform("Parameters", &[delta, 0., 0., 0.]);
    value::pointwise(source, operation).unwrap()
}

#[test]
fn first_poll_yields_before_dispatching_cold_processing_and_attachment_programs() {
    use std::{
        sync::atomic::AtomicBool,
        task::{Wake, Waker},
    };

    #[derive(Default)]
    struct Reschedule(AtomicBool);
    impl Wake for Reschedule {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    use futures_util::FutureExt;
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let input = source(Arc::new(Pixels(Arc::default())));
    let _resident = context
        .request_image_on_worker(request(&context, input.clone()), &queue, || false)
        .unwrap();

    for texture in [false, true] {
        let draw = |delta| {
            let evaluation = request(&context, shifted(input.clone(), delta));
            let evaluation = if texture {
                evaluation.with_texture(mapped_alpha(5))
            } else {
                evaluation
            };
            context.request_images(&queue, vec![evaluation])
        };
        let before = context.compiled_program_count();
        {
            // A worker wait cannot wake while paused. A cooperative yield must
            // schedule its own second poll before it reaches dispatch.
            let _hold = worker::testing::pause();
            let _watch = queue.observe_submissions(|| panic!("submitted before compilation"));
            let wakes = Arc::new(Reschedule::default());
            let waker = Waker::from(wakes.clone());
            let mut work = Box::pin(draw(3.));
            assert!(
                work.as_mut()
                    .poll(&mut std::task::Context::from_waker(&waker))
                    .is_pending()
            );
            assert!(wakes.0.load(Ordering::SeqCst));
            assert_eq!(context.compiled_program_count(), before);
        }
        let mut pending = Box::pin(draw(3.));
        assert!(pending.as_mut().now_or_never().is_none());
        pollster::block_on(pending).unwrap();
        assert!(context.compiled_program_count() > before);
        // A different uniform value needs a fresh result, not a cached buffer.
        draw(4.)
            .now_or_never()
            .expect("warm draw dispatched a worker")
            .unwrap();
    }
}

#[test]
fn compiled_consumers_share_one_upload_only_while_the_batch_needs_it() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let input = source(Arc::new(Pixels(reads.clone())));
    let other_reads = Arc::new(AtomicUsize::new(0));
    let other = source(Arc::new(SeparatePixels {
        reads: other_reads.clone(),
        identity: 1,
    }));
    let _resident = context
        .request_image_on_worker(request(&context, other.clone()), &queue, || false)
        .unwrap();
    let requests = vec![
        request(&context, shifted(input.clone(), 3.)),
        request(&context, shifted(other, 5.)),
        request(&context, shifted(input.clone(), 7.)),
    ];
    let mut batch = Box::pin(context.request_images(&queue, requests));
    assert!(futures_util::FutureExt::now_or_never(batch.as_mut()).is_none());
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    let images = pollster::block_on(batch).unwrap();
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(other_reads.load(Ordering::SeqCst), 1);
    assert_eq!(images.len(), 3);
    for (image, shift) in images.iter().zip([3., 5., 7.]) {
        let pixels = read_buffer(&device, &queue, image.buffer());
        assert_eq!(pixels[0], [shift, 0., -2., 8.]);
        assert_eq!(pixels[31], [7. + shift, 3., -2., 8.]);
    }
    assert!(
        context
            .materializations()
            .ready::<ImageLayout>(input.identity().unwrap())
            .is_empty()
    );
}

#[test]
fn sharing_a_requested_root_respects_its_reservation_in_either_order() {
    let (device, queue) = crate::evaluation::test_device();
    for reverse in [false, true] {
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 4096,
            },
        );
        let reads = Arc::new(AtomicUsize::new(0));
        let input = source(Arc::new(Pixels(reads.clone())));
        let mut requests = vec![
            request(&context, input.clone()),
            request(&context, shifted(input.clone(), 3.)),
        ];
        if reverse {
            requests.reverse();
        }
        let mut batch = Box::pin(context.request_images(&queue, requests));
        assert!(futures_util::FutureExt::now_or_never(batch.as_mut()).is_none());
        let images = pollster::block_on(batch).unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        drop(images);
        assert_eq!(
            context.retained_bytes(),
            0,
            "root requested without retention"
        );
    }
}

#[test]
fn prepared_requests_share_production_without_pinning_finished_source_inputs() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let input = source(Arc::new(Pixels(reads.clone())));
    let key = input
        .output([0, 0, 8, 4].into())
        .unwrap()
        .identity()
        .unwrap()
        .clone();
    let root = shifted(input.clone(), 3.);
    let mut requests = context
        .materialize_many(
            &queue,
            &context.materializations(),
            vec![request(&context, root.clone()), request(&context, root)],
        )
        .unwrap();
    let first = pollster::block_on(requests.remove(0)).unwrap();
    let second = pollster::block_on(requests.remove(0)).unwrap();
    assert!(Arc::ptr_eq(&first.image, &second.image));
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert!(
        context
            .materializations()
            .ready::<ImageLayout>(&key)
            .is_empty(),
        "completed outputs do not pin their finished source uploads"
    );
    drop(first);
    let changed = pollster::block_on(
        context
            .materialize_many(
                &queue,
                &context.materializations(),
                vec![request(&context, shifted(input, 5.))],
            )
            .unwrap()
            .remove(0),
    )
    .unwrap();
    assert_eq!(
        reads.load(Ordering::SeqCst),
        2,
        "zero optional retention does not promise reuse after the last source consumer"
    );
    let pixels = super::super::super::execute::read(&device, &queue, changed.as_buffer().unwrap());
    assert_eq!(pixels[0], [5., 0., -2., 8.]);
    assert_eq!(pixels[31], [12., 3., -2., 8.]);
    assert_eq!(context.retained_bytes(), 0);
    drop((second, changed));
    assert!(
        context
            .materializations()
            .ready::<ImageLayout>(&key)
            .is_empty()
    );
}
