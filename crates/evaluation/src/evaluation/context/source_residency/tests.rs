use super::*;
use crate::evaluation::test_support::block_mean;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[test]
fn large_source_admission_counts_bytes_in_the_lossless_upload_format() {
    let region = CellRegion::new([0; 2], [11_648, 8_736]);
    let grid = Grid::axis_aligned([0.; 2], [1.; 2]);
    let demand = Region {
        bounds: region,
        grid,
    };
    let uint = ImageLayout {
        domain: Domain {
            bounds: Some(region),
            grid,
        },
        region,
        format: ImageFormat::Rgba16Uint,
        backing: ImageBacking::Texture,
    };
    let float = ImageLayout {
        format: ImageFormat::Rgba32Float,
        ..uint
    };

    assert!(!admitted(
        uint,
        demand,
        Context::DEFAULT_SOURCE_TEXTURE_LIMIT
    ));
    assert!(admitted(uint, demand, 1 << 30));
    assert!(!admitted(float, demand, 1 << 30));
    assert!(admitted(float, demand, 3 << 30));
}

#[test]
fn upload_admission_measures_demand_in_source_cells() {
    let region = CellRegion::new([0; 2], [4096, 3072]);
    let source = ImageLayout {
        domain: Domain {
            bounds: Some(region),
            grid: Grid::axis_aligned([-10., -4.], [2.; 2]),
        },
        region,
        format: ImageFormat::Rgba16Uint,
        backing: ImageBacking::Texture,
    };
    let admits = |width| {
        admitted(
            source,
            Region {
                bounds: CellRegion::new([0; 2], [width, 6144]),
                grid: Grid::axis_aligned([-10., -4.], [1.; 2]),
            },
            96 << 20,
        )
    };
    assert!(!admits(4094));
    assert!(admits(4096));
}

#[test]
fn upload_footprint_bounds_sheared_demand_and_preserves_edge_extension() {
    let source = CellRegion::new([3, 5], [12, 8]);
    let grid = Grid::axis_aligned([0.; 2], [1.; 2]);
    let mut demand = Region {
        bounds: CellRegion::new([0, 0], [2, 3]),
        grid: Grid {
            axes: [[3., 0.], [1., 2.]],
            ..Grid::axis_aligned([1., 8.], [3., 2.])
        },
    };
    assert_eq!(clipped_footprint(demand, source, grid), Some(7 * 5));

    demand.grid.origin = [50., 80.];
    assert_eq!(clipped_footprint(demand, source, grid), Some(1));

    demand.grid.axes[1] = [1., 0.];
    assert_eq!(clipped_footprint(demand, source, grid), None);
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
fn narrow_first_batch_shares_one_lossless_source_upload_without_retention() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let (source, root, domain) = fixture(false);
    let regions = [CellRegion::new([0; 2], [8, 8]), domain.finite().unwrap()];
    let requests = regions.map(|bounds| evaluate(&context, &root, bounds, [32, 16]));
    let mut job = Box::pin(context.request_images(&queue, requests.into()));
    assert!(futures_util::FutureExt::now_or_never(job.as_mut()).is_none());
    let images = pollster::block_on(job).unwrap();
    assert_eq!(images.len(), regions.len());
    for (bounds, image) in regions.into_iter().zip(images) {
        let pixels = crate::evaluation::read_buffer(&device, &queue, image.pixels());
        assert_eq!(
            pixels,
            vec![[9.25, -1.5, 80000.5, 1.]; bounds.width as usize * bounds.height as usize]
        );
        assert_eq!(source.reads.load(Relaxed), 2048 * 1024);
    }
    assert_eq!(context.retained_bytes(), 0);
    let demand = evaluate(&context, &root, regions[1], [32, 16]);
    let _next = context
        .acquire_source(&queue, std::iter::once(&demand), true, &|| false)
        .unwrap();
    assert_eq!(
        source.reads.load(Relaxed),
        2 * 2048 * 1024,
        "the completed batch must release its source"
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
        let image = pollster::block_on(context.request_images(&queue, vec![request]))
            .unwrap()
            .remove(0);
        if image.inspect_recording(|recording| recording.is_some()) {
            image.submit(&queue, |_| Ok(()), || || {}).unwrap();
        }
        let pixels = image.pixels().clone();
        assert_eq!(
            crate::evaluation::read_buffer(&device, &queue, &pixels),
            vec![[9.25 + offset as f32, -1.5, 80000.5, 1.]; 32 * 16]
        );
    };

    produce(1);
    assert_eq!(source.reads.load(Relaxed), cells);
    assert_eq!(
        context.retained_bytes(),
        source_bytes,
        "reading a resident texture must not retain duplicate expanded camera buffers"
    );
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
    let first = context
        .acquire_source(&queue, std::iter::once(&request), true, &|| false)
        .unwrap();
    let texture = Arc::downgrade(&first.image);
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
fn traversal_falls_back_to_tiles_for_narrow_demand_oversized_sources_or_failed_uploads() {
    let (device, queue) = crate::evaluation::test_device();
    let tile = [4, 4];
    for (width, limit, fail_strips, expect_resident) in [
        (32, 32 << 20, false, true),
        (32, 31 << 20, false, false),
        (8, 32 << 20, false, false),
        (32, 32 << 20, true, false),
    ] {
        let (source, root, _) = fixture(fail_strips);
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 64 << 20,
            },
        )
        .with_source_texture_limit(limit);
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
fn traversal_does_not_upload_through_a_stored_reusable_input() {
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
        prefix.for_reuse(),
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
