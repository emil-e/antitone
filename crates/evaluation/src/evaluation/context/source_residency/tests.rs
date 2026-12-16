use super::*;
use crate::evaluation::test_support::block_mean;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[test]
fn upload_footprint_bounds_sheared_demand_and_preserves_edge_extension() {
    let source = CellRegion::new([3, 5], [12, 8]);
    let mut demand = Region {
        bounds: CellRegion::new([0, 0], [2, 3]),
        grid: Grid {
            axes: [[3., 0.], [1., 2.]],
            ..Grid::axis_aligned([1., 8.], [3., 2.])
        },
    };
    assert_eq!(clipped_footprint(demand, source), Some(7 * 5));

    demand.grid.origin = [50., 80.];
    assert_eq!(clipped_footprint(demand, source), Some(1));

    demand.grid.axes[1] = [1., 0.];
    assert_eq!(clipped_footprint(demand, source), None);
}

struct Samples {
    reads: AtomicU64,
    fail_strips: bool,
}

impl Source for Samples {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(CellRegion::new([0, 0], [2048, 1024])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("resident run test source"))
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        if self.fail_strips && region.width == 2048 {
            return Err(Error::GpuOutOfMemory("test texture strip failure".into()));
        }
        let cells = u64::from(region.width) * u64::from(region.height);
        self.reads.fetch_add(cells, Relaxed);
        Ok(vec![[9.25, -1.5, 80000.5, 1.]; cells as usize])
    }
}

fn fixture(fail_strips: bool) -> (Arc<Samples>, Value, Domain) {
    let source = Arc::new(Samples {
        reads: 0.into(),
        fail_strips,
    });
    let domain = Domain {
        bounds: Some(CellRegion::new([0; 2], [32, 16])),
        grid: Grid::axis_aligned([0.; 2], [64.; 2]),
    };
    let root = block_mean(value::source(source.clone()), domain, [64; 2]);
    (source, root, domain)
}

fn evaluate(context: &Context, root: &Value, bounds: CellRegion, tile: [u32; 2]) -> Evaluation {
    context
        .request(
            root.clone(),
            Region {
                bounds,
                grid: root.domain().grid,
            },
            Tiling { tile },
        )
        .unwrap()
}

#[test]
fn pending_deliveries_share_one_lossless_source_upload_for_the_run() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let (source, root, domain) = fixture(false);
    let run = EvaluationRun::default();
    let full = domain.finite().unwrap();
    let pending = [full, CellRegion::new([0; 2], [8, 8])].map(|bounds| {
        let ImageDelivery::Pending(job) = context
            .request_images(vec![evaluate(&context, &root, bounds, [32, 16])])
            .unwrap()
        else {
            panic!("without an upload the reduction should require worker production");
        };
        (bounds, job)
    });
    for (bounds, job) in pending {
        let [image] = pollster::block_on(job.finish(&queue, &run, || false))
            .unwrap()
            .try_into()
            .ok()
            .unwrap();
        let pixels = crate::evaluation::read_buffer(&device, &queue, image.pixels());
        assert_eq!(
            pixels,
            vec![[9.25, -1.5, 80000.5, 1.]; bounds.width as usize * bounds.height as usize]
        );
        assert_eq!(source.reads.load(Relaxed), 2048 * 1024);
    }
    let Some(lease) = run.source.get().and_then(Option::as_ref) else {
        panic!("the broad request must have leased the developed source");
    };
    let image = Arc::downgrade(&lease.image);
    drop(run);
    assert!(
        image.upgrade().is_none(),
        "zero retention keeps only the active run's lease"
    );
}

#[test]
fn independent_views_reuse_a_budgeted_source_upload_across_pixel_edits() {
    let (device, queue) = crate::evaluation::test_device();
    let (source, _, domain) = fixture(false);
    let camera = value::source(source.clone());
    let cells = 2048 * 1024;
    let source_bytes = cells * ImageFormat::Rgba32Float.pixel_bytes();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 2 * source_bytes,
        },
    );
    let full = domain.finite().unwrap();
    let produce = |offset: u32| {
        let edited = value::pointwise(
            camera.clone(),
            value::Operation::new(
                "view source retention edit",
                offset,
                format!(
                    "fn pixel(p: vec2i, g: vec2f, a: vec4f) -> vec4f {{ return a + vec4f({offset}.0, 0., 0., 0.); }}"
                ),
                "pixel",
                value::Access::Pointwise,
            ),
        )
        .unwrap();
        let root = block_mean(edited, domain, [64; 2]);
        let request = evaluate(&context, &root, full, [16, 8]).without_retention();
        let pixels = match context.request_images(vec![request]).unwrap() {
            ImageDelivery::Pending(job) => {
                pollster::block_on(job.finish(&queue, &EvaluationRun::default(), || false))
                    .unwrap()
                    .remove(0)
                    .pixels()
                    .clone()
            }
            ImageDelivery::Drawable(mut images) => {
                let image = images.remove(0);
                if image.inspect_recording(|recording| recording.is_some()) {
                    image.submit(&queue, |_| Ok(()), || || {}).unwrap();
                }
                image.pixels().clone()
            }
        };
        assert_eq!(
            crate::evaluation::read_buffer(&device, &queue, &pixels),
            vec![[9.25 + offset as f32, -1.5, 80000.5, 1.]; 32 * 16]
        );
    };

    produce(1);
    assert_eq!(source.reads.load(Relaxed), cells);
    assert!(context.retained_bytes() >= source_bytes);
    produce(2);
    assert_eq!(source.reads.load(Relaxed), cells);

    context.set_retention_limit(0);
    assert_eq!(context.retained_bytes(), 0);
    produce(3);
    assert_eq!(source.reads.load(Relaxed), 2 * cells);
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn a_cached_source_survives_eviction_between_acquisition_and_the_first_tile() {
    let (device, queue) = crate::evaluation::test_device();
    let (source, root, domain) = fixture(false);
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    );
    let tile = [4, 4];
    let request = evaluate(&context, &root, domain.finite().unwrap(), tile);
    let first = EvaluationRun::default();
    assert!(first.prepare_sources(&context, &queue, &request, &|| false));
    let texture = Arc::downgrade(&first.source.get().unwrap().as_ref().unwrap().image);
    drop(first);
    assert_eq!(context.retained_bytes(), 32 << 20);

    let mut traversal = context.traversal(&queue, request, || Ok(())).unwrap();
    context.set_retention_limit(0);
    assert_eq!(context.retained_bytes(), 0);
    assert!(texture.upgrade().is_some());
    deliver_first_tile(&mut traversal, tile);
    assert_eq!(source.reads.load(Relaxed), 2048 * 1024);
    drop(traversal);
    assert!(texture.upgrade().is_none());
}

#[test]
fn traversal_admits_from_total_demand_and_falls_back_for_narrow_or_failed_uploads() {
    let (device, queue) = crate::evaluation::test_device();
    let tile = [4, 4];
    for (width, fail_strips, expect_resident) in
        [(32, false, true), (8, false, false), (32, true, false)]
    {
        let (source, root, _) = fixture(fail_strips);
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 64 << 20,
            },
        );
        let bounds = CellRegion::new([0; 2], [width, 16]);
        let mut traversal = context
            .traversal(&queue, evaluate(&context, &root, bounds, tile), || Ok(()))
            .unwrap();
        let full_source = 2048 * 1024;
        assert_eq!(
            source.reads.load(Relaxed),
            if expect_resident { full_source } else { 0 }
        );
        assert_eq!(
            context.retained_bytes(),
            0,
            "streaming uses a transient upload"
        );
        deliver_first_tile(&mut traversal, tile);
        let reads = source.reads.load(Relaxed);
        if expect_resident {
            assert_eq!(reads, full_source, "reuse the full upload");
        } else {
            assert!(
                reads > 0 && reads < full_source,
                "read only the tile's source footprint"
            );
        }
    }
}

#[test]
fn traversal_does_not_upload_through_an_already_stored_input() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let (source, prefix, domain) = fixture(false);
    let bounds = domain.finite().unwrap();
    let tile = [4, 4];
    let scope = context.materializations();
    let _stored = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                evaluate(&context, &prefix, bounds, tile),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let root = value::pointwise(
        prefix,
        value::Operation::new(
            "subsequent grade",
            1u32,
            "fn pixel(p: vec2i, g: vec2f, a: vec4f) -> vec4f { return a * 2.; }",
            "pixel",
            value::Access::Pointwise,
        ),
    )
    .unwrap();
    let reads = source.reads.load(Relaxed);
    assert!(
        reads > 0,
        "the stored prefix should need camera pixels to produce"
    );
    let mut traversal = context
        .traversal(&queue, evaluate(&context, &root, bounds, tile), || Ok(()))
        .unwrap();
    deliver_first_tile(&mut traversal, tile);
    assert_eq!(source.reads.load(Relaxed), reads);
}

fn deliver_first_tile(
    traversal: &mut Traversal<'_, impl Fn() -> Result<(), Error>>,
    tile: [u32; 2],
) {
    traversal
        .deliver(
            CellRegion::new([0; 2], tile),
            Sink {
                encode: |_: &mut wgpu::CommandEncoder, _: CellRegion, _: &wgpu::Buffer| Ok(()),
                submitted: || {},
            },
            BlockProbe::default(),
        )
        .unwrap();
}
