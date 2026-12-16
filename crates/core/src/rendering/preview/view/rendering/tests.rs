use super::*;

use crate::evaluation as e;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Coordinates(Arc<AtomicUsize>);
impl e::Source for Coordinates {
    fn domain(&self) -> e::Domain {
        e::Domain {
            bounds: Some([0, 0, 8, 4].into()),
            grid: e::Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn identity(&self) -> Option<e::RetainedKey> {
        Some(e::RetainedKey::new("described view coordinates"))
    }

    fn read(&self, region: e::CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| [x as f32, y as f32, -2., 8.]))
            .collect())
    }
}

fn endpoint(input: e::Value, delta: f32) -> e::Value {
    e::value::pointwise(
        input,
        e::value::Operation::new(
            "selected view stage", delta.to_bits(),
            "struct Parameters { delta:vec4f } fn pixel(p:vec2i,position:vec2f,a:vec4f,v:Parameters)->vec4f { return vec4f(a.rgb+v.delta.xyz,a.w); }",
            "pixel", e::value::Access::Pointwise,
        ).with_uniform("Parameters", &[delta, 0., 0., 0.]),
    ).unwrap()
}

#[test]
fn view_records_from_a_transient_native_source() {
    use e::ImageFormat::{Rgba16Uint, Rgba32Float};

    struct Samples(e::ImageFormat);
    impl e::Source for Samples {
        fn domain(&self) -> e::Domain {
            e::Domain {
                bounds: Some([0, 0, 8, 4].into()),
                grid: e::Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }
        fn identity(&self) -> Option<e::RetainedKey> {
            Some(e::RetainedKey::new("native view input"))
        }
        fn storage_format(&self) -> e::ImageFormat {
            self.0
        }
        fn read_u16(
            &self,
            region: e::CellRegion,
        ) -> Result<Vec<[u16; 4]>, crate::evaluation::Error> {
            assert_eq!(self.0, Rgba16Uint);
            Ok(vec![
                [65535, 41, 7, 3];
                (region.width * region.height) as usize
            ])
        }
        fn read(&self, region: e::CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            assert_eq!(self.0, Rgba32Float);
            Ok(vec![
                [80000.5, -1.25, 7.125, 3.];
                (region.width * region.height) as usize
            ])
        }
    }
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let frame = FrameRaster::full(
        crate::geometry::Composition::new(
            [0, 0, 8, 4].into(),
            Default::default(),
            Default::default(),
        )
        .unwrap(),
    )
    .unwrap();

    for (format, expected) in [
        (Rgba16Uint, [65537., 41., 7., 3.]),
        (Rgba32Float, [80002.5, -1.25, 7.125, 3.]),
    ] {
        let context = Context::new(
            &device,
            e::CachePolicy {
                generated_bytes: 1 << 20,
            },
        );
        let input = e::source(Arc::new(Samples(format)));
        let region = input.domain().finite().unwrap();
        let evaluation = context
            .request(
                input.clone(),
                e::Region {
                    bounds: region,
                    grid: input.domain().grid,
                },
                e::Tiling {
                    tile: [region.width, region.height],
                },
            )
            .unwrap()
            .without_retention();
        let lease = pollster::block_on(
            context
                .materialize(
                    &queue,
                    &context.materializations(),
                    evaluation,
                    format,
                    e::ImageBacking::Texture,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(context.retained_bytes(), 0, "the upload is only leased");
        let request = Request::new(
            context.clone(),
            kernels.clone(),
            vec![
                ImageRequest::new(
                    endpoint(input.clone(), 2.),
                    SourceRequest::for_frame(frame).unwrap(),
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let product = request.ready().unwrap().remove(0);
        drop(lease);

        assert!(product.image.has_pending_work());
        product.image.submit(&queue, |_| Ok(()), || || {}).unwrap();
        assert_eq!(
            crate::evaluation_gpu::read_rgba32f(&device, &queue, product.pixels()),
            vec![expected; 32]
        );
    }
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render",
    feature = "ocio-reference"
))]
#[test]
fn live_view_buffers_are_reused_without_retaining_unused_source_inputs() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let input = e::source(Arc::new(Coordinates(reads.clone())));
    let frame = FrameRaster::full(
        crate::geometry::Composition::new(
            [0, 0, 8, 4].into(),
            Default::default(),
            Default::default(),
        )
        .unwrap(),
    )
    .unwrap();
    let spec = SourceRequest::for_frame(frame).unwrap();
    let make = |renderer: Arc<crate::render_fixture::RenderFixture>, delta| {
        renderer.evaluation().set_retention_limit(0);
        let request = Request::new(
            renderer.evaluation().clone(),
            kernels.clone(),
            vec![ImageRequest::new(endpoint(input.clone(), delta), spec.clone()).unwrap()],
        )
        .unwrap();
        let product =
            pollster::block_on(request.produce(&queue, &e::EvaluationRun::default(), || false))
                .unwrap()
                .unwrap()
                .remove(0);
        let capture = crate::photographic::graph::request::PhotographRequest::inspection(
            crate::photographic::parameters::ProcessingParameters::source(),
        )
        .unwrap();
        let target = crate::rendering::OutputTarget::Srgb;
        let endpoint = pollster::block_on(
            crate::photographic::graph::composition::preview::preview_display(
                &capture,
                product.definition.clone(),
                renderer.looks(),
                renderer.drt(target),
            ),
        )
        .unwrap();
        crate::rendering::preview::view::DisplayFrame::from_value(
            &device, product, capture, target, endpoint,
        )
        .unwrap()
    };
    let buffer = |view: &crate::rendering::preview::view::DisplayFrame| {
        view.product().unwrap().pixels().clone()
    };
    let first = make(renderer.clone(), 3.);
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    let independent =
        pollster::block_on(crate::render_fixture::RenderFixture::new(&device, &queue)).unwrap();
    let recomputed = make(independent, 3.);
    assert!(first.same_source_definition_as(&recomputed));
    assert_ne!(buffer(&first), buffer(&recomputed));
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    let reused = make(renderer.clone(), 3.);
    assert_eq!(buffer(&reused), buffer(&first));
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    let edited = make(renderer, 5.);
    assert!(edited.same_source_definition_as(&first));
    assert_ne!(buffer(&edited), buffer(&first));
    assert_eq!(
        reads.load(Ordering::Relaxed),
        3,
        "completed frames do not pin source inputs at zero retention"
    );
}

#[test]
fn arbitrary_image_endpoints_share_the_recorded_and_produced_view_request() {
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let context = Context::new(
        &device,
        e::CachePolicy {
            generated_bytes: 1 << 20,
        },
    );
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let scope = context.materializations();
    let count = Arc::new(AtomicUsize::new(0));
    let input = e::source(Arc::new(Coordinates(count.clone())));
    let frame = FrameRaster::full(
        crate::geometry::Composition::new(
            [0, 0, 8, 4].into(),
            Default::default(),
            Default::default(),
        )
        .unwrap(),
    )
    .unwrap();
    let request = |definition| {
        Request::new(
            context.clone(),
            kernels.clone(),
            vec![ImageRequest::new(definition, SourceRequest::for_frame(frame).unwrap()).unwrap()],
        )
        .unwrap()
    };

    let cold = request(endpoint(input.clone(), 3.));
    assert!(cold.ready().is_none());
    let first = pollster::block_on(cold.produce(&queue, &e::EvaluationRun::default(), || false))
        .unwrap()
        .unwrap()
        .remove(0);
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, first.pixels())[0],
        [3., 0., -2., 8.]
    );
    assert_eq!(count.load(Ordering::Relaxed), 1);

    let selected = endpoint(input, 5.);
    let identity = selected
        .output(selected.domain().finite().unwrap())
        .unwrap()
        .identity()
        .unwrap()
        .clone();
    let hot = request(selected.clone());
    let next = hot.ready().unwrap().remove(0);
    assert!(next.definition.same_definition(&selected));
    assert!(
        scope
            .find_ready::<e::ImageLayout>(&identity, |_| true)
            .is_none(),
        "abandoned preparation cannot publish pixels"
    );
    assert!(next.image.has_pending_work());
    next.image.submit(&queue, |_| Ok(()), || || {}).unwrap();
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let pixels = crate::evaluation_gpu::read_rgba32f(&device, &queue, next.pixels());
    assert_eq!(pixels[0], [5., 0., -2., 8.]);
    assert_eq!(pixels[31], [12., 3., -2., 8.]);
    assert_eq!(
        count.load(Ordering::Relaxed),
        1,
        "a different endpoint uses the live input without another source read"
    );
    assert!(context.retained_bytes() > 0);
    assert!(context.retained_bytes() <= 1 << 20);

    let cold_context = Context::new(&device, e::CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let input = e::source(Arc::new(Coordinates(reads.clone())));
    let make_cold = |delta| {
        Request::new(
            cold_context.clone(),
            kernels.clone(),
            vec![
                ImageRequest::new(
                    endpoint(input.clone(), delta),
                    SourceRequest::for_frame(frame).unwrap(),
                )
                .unwrap(),
            ],
        )
        .unwrap()
    };
    let mut view = make_cold(7.);
    view.underlay = Some(Box::new(make_cold(9.)));
    assert!(view.underlay_pending());
    assert!(view.ready().is_none());
    let run = e::EvaluationRun::default();
    let detail = pollster::block_on(view.produce(&queue, &run, || false))
        .unwrap()
        .unwrap();
    assert_eq!(detail.len(), 1);
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, detail[0].pixels())[0][0],
        7.
    );
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    assert!(
        view.underlay_pending(),
        "displayable detail must not require underlay production"
    );
    pollster::block_on(view.produce_underlay(&queue, &run, || false)).unwrap();
    let ready = view.ready().unwrap();
    assert_eq!(ready.len(), 2);
    assert!(Arc::ptr_eq(&detail[0], &ready[0]));
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, ready[1].pixels())[0][0],
        9.
    );
    assert!(
        scope
            .find_ready::<e::ImageLayout>(&identity, |_| true)
            .is_some()
    );
}

#[test]
fn worker_production_preserves_memory_failure_without_publishing_a_view() {
    struct FailedAllocation;
    impl e::Source for FailedAllocation {
        fn domain(&self) -> e::Domain {
            Coordinates(Arc::new(AtomicUsize::new(0))).domain()
        }
        fn identity(&self) -> Option<e::RetainedKey> {
            Some(e::RetainedKey::new("failing view allocation"))
        }
        fn read(&self, _: e::CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            Err(Error::GpuOutOfMemory("injected source upload failure".into()).into())
        }
    }
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let frame = FrameRaster::full(
        crate::geometry::Composition::new(
            [0, 0, 8, 4].into(),
            Default::default(),
            Default::default(),
        )
        .unwrap(),
    )
    .unwrap();
    let request = Request::new(
        renderer.evaluation().clone(),
        kernels,
        vec![
            ImageRequest::new(
                endpoint(e::source(Arc::new(FailedAllocation)), 3.),
                SourceRequest::for_frame(frame).unwrap(),
            )
            .unwrap(),
        ],
    )
    .unwrap();
    assert!(request.ready().is_none());
    let result =
        pollster::block_on(request.produce(&queue, &e::EvaluationRun::default(), || false));
    assert!(matches!(result, Err(Error::GpuOutOfMemory(_))));
    assert!(
        request.ready().is_none(),
        "a failed production cannot publish an image"
    );
}
