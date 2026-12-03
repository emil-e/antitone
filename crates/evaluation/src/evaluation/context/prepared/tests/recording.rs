use super::*;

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
        assert!(recorded.inspect_recording(|recording| recording.is_some()));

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
    assert!(recorded.inspect_recording(|recording| recording.is_none()));
    assert!(Arc::ptr_eq(&published().unwrap().image, &image.image));
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert!(complete.load(Ordering::Acquire));
    assert_eq!(
        super::super::super::super::execute::read(&device, &queue, &recorded.pixels),
        (0..32)
            .map(|i| [(i % 8) as f32, (i / 8) as f32, -2., 8.])
            .collect::<Vec<_>>()
    );
    assert_eq!(reads.load(Ordering::SeqCst), 0);
}
