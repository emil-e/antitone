use crate::Error;
use crate::evaluation::*;
use crate::gaussian::operation as gaussian;
use crate::reconstruction::{Mapping, SOURCE_TILE, reconstruct_complete, reconstruct_mapped};
use CellRegion as Rect;
use std::sync::Arc;

pub(crate) use crate::streamed_values::{Square, TiledSquare, cpu_boundary, fixture};

pub(crate) fn output(mapping: Mapping, region: Rect) -> Domain {
    Domain {
        bounds: Some(region),
        grid: Grid {
            origin: mapping.start,
            axes: mapping.axes,
            pitch: mapping.axes.map(|a| a[0].hypot(a[1])),
            coverage: 8,
        },
    }
}
pub(crate) fn materialize(root: Value, tile: [u32; 2]) -> Vec<[f32; 4]> {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let request = super::request(&context, root, tile);
    let image = super::materialize(&context, &queue, request, ImageBacking::Buffer);
    assert_eq!(context.retained_bytes(), 0);
    crate::evaluation_gpu::read_rgba32f(&device, &queue, image.as_buffer().unwrap())
}

fn produce_batch(
    context: &Context,
    queue: &crate::gpu::submission::Queue,
    evaluations: Vec<Evaluation>,
) -> Vec<SuppliedImage> {
    let mut work = Box::pin(context.request_images(queue, evaluations.clone()));
    assert!(futures_util::FutureExt::now_or_never(work.as_mut()).is_none());
    let images = pollster::block_on(work).unwrap();
    assert!(images.iter().all(|image| !image.has_pending_work()));
    assert_eq!(images.len(), evaluations.len());
    images
        .iter()
        .zip(&evaluations)
        .map(|(image, request)| {
            image
                .supplied(request.image(), request.region().bounds)
                .unwrap()
        })
        .collect()
}

#[test]
fn nested_workers_execute_without_a_parent_residual_byte_allowance() {
    let (input, reads) = fixture([512, 256], vec![[1.; 4]; 512 * 256]);
    let map = Mapping {
        start: [0.; 2],
        axes: [[512., 0.], [0., 256.]],
    };
    let inner =
        reconstruct_mapped(cpu_boundary(input), output(map, [0, 0, 1, 1].into()), map).unwrap();
    let root = Value::from_operation(inner.domain(), Some(inner), Square);
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let request = super::request(&context, root, [1, 1]);
    assert!(
        futures_util::FutureExt::now_or_never(
            context.request_images(&queue, vec![request.clone()])
        )
        .is_none()
    );
    assert!(
        reads.lock().unwrap().is_empty(),
        "planning remains metadata-only"
    );
    let image = super::materialize(&context, &queue, request, ImageBacking::Buffer);
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, image.as_buffer().unwrap()),
        vec![[1., 1., 1., 9.]]
    );
    assert_eq!(
        reads
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.width * r.height)
            .sum::<u32>(),
        512 * 256
    );
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn shared_neighbourhoods_preserve_individual_results_without_reacquiring_the_same_source() {
    let (input, reads) = fixture([128, 64], vec![[-2., 3., 4., 1.]; 128 * 64]);
    let input = gaussian::blur(input, 1.).unwrap();
    let roots: Vec<_> = [128., 127.]
        .into_iter()
        .map(|width| {
            let mapping = Mapping {
                start: [0.; 2],
                axes: [[width, 0.], [0., 64.]],
            };
            reconstruct_mapped(input.clone(), output(mapping, [0, 0, 1, 1].into()), mapping)
                .unwrap()
        })
        .collect();
    let budget = Tiling { tile: [1, 1] };
    let expected: Vec<_> = roots
        .iter()
        .map(|root| materialize(root.clone(), budget.tile))
        .collect();
    reads.lock().unwrap().clear();
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let requests = roots
        .into_iter()
        .map(|root| super::request(&context, root, budget.tile))
        .collect();
    let images = produce_batch(&context, &queue, requests);
    for (image, expected) in images.iter().zip(expected) {
        let actual = crate::evaluation_gpu::read_rgba32f(&device, &queue, image.pixels());
        assert_eq!(actual.len(), 1);
        for (a, b) in actual[0].iter().zip(expected[0]) {
            assert!(
                (*a - b).abs() < 2e-5,
                "batched={actual:?}, individual={expected:?}"
            );
        }
    }
    assert_eq!(
        reads
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.width * r.height)
            .sum::<u32>(),
        128 * 64
    );
}

#[test]
fn disjoint_reconstruction_targets_skip_source_units_that_cannot_contribute() {
    let (input, reads) = fixture(
        [1536, 16],
        (0..1536 * 16)
            .map(|i| {
                if i % 1536 < 768 {
                    [-2., 3., 4., 1.]
                } else {
                    [5., -4., 8., 2.]
                }
            })
            .collect(),
    );
    let roots = [0., 1520.].into_iter().map(|x| {
        let map = Mapping {
            start: [x, 0.],
            axes: [[16., 0.], [0., 16.]],
        };
        reconstruct_mapped(input.clone(), output(map, [0, 0, 1, 1].into()), map).unwrap()
    });
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let requests = roots
        .map(|root| super::request(&context, root, [1, 1]))
        .collect();
    let images = produce_batch(&context, &queue, requests);
    for (image, expected) in images.iter().zip([[-2., 3., 4., 9.], [5., -4., 8., 10.]]) {
        let value = crate::evaluation_gpu::read_rgba32f(&device, &queue, image.pixels());
        assert_eq!(value, vec![expected]);
    }
    let reads = reads.lock().unwrap();
    assert!(reads.len() > 1);
    assert!(reads.iter().map(|r| r.width * r.height).sum::<u32>() < 1536 * 16);
    assert!(
        reads.iter().all(|r| r.right() <= 512 || r.x >= 1024),
        "neither output can read the middle source column: {reads:?}"
    );
}

#[test]
fn related_reconstructions_share_source_traversal_and_duplicate_roots_share_one_image() {
    let values = (0..8192)
        .map(|i| {
            [
                if i % 2 == 0 { -1. } else { 3. },
                2.,
                -4.,
                if i % 128 == 0 { 1. } else { 2. },
            ]
        })
        .collect();
    let (input, reads) = fixture([128, 64], values);
    let input = Value::from_operation(input.domain(), Some(input), TiledSquare);
    let detail = Mapping {
        start: [32., 16.],
        axes: [[32., 0.], [0., 16.]],
    };
    let whole = Mapping {
        start: [0.; 2],
        axes: [[128., 0.], [0., 64.]],
    };
    let detail =
        reconstruct_mapped(input.clone(), output(detail, [0, 0, 2, 2].into()), detail).unwrap();
    let whole = reconstruct_mapped(input, output(whole, [0, 0, 1, 1].into()), whole).unwrap();
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let evaluations = [detail.clone(), whole, detail]
        .into_iter()
        .map(|root| super::request(&context, root, [2, 2]))
        .collect();
    let images = produce_batch(&context, &queue, evaluations);
    assert_eq!(images[0].pixels(), images[2].pixels());
    assert_ne!(images[0].pixels(), images[1].pixels());
    for (index, image) in images.iter().enumerate() {
        let values = crate::evaluation_gpu::read_rgba32f(&device, &queue, image.pixels());
        for p in values {
            for (a, b) in p[..3].iter().zip([5., 4., 16.]) {
                assert!((*a - b).abs() < 2e-5, "{p:?}");
            }
            assert_eq!(p[3], if index == 1 { 11. } else { 10. });
        }
    }
    let reads = reads.lock().unwrap();
    assert!(reads.len() > 1, "exercise bounded shared traversal");
    assert_eq!(
        reads
            .iter()
            .map(|r| u64::from(r.width) * u64::from(r.height))
            .sum::<u64>(),
        8192
    );
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn large_aperture_bounds_source_reads_and_applies_upstream_math_before_averaging() {
    let size = [1024, 128];
    let values = (0..size[1])
        .flat_map(|y| {
            (0..size[0]).map(move |x| {
                [
                    if (x + y) % 2 == 0 { -1. } else { 3. },
                    2.,
                    -4.,
                    if x == 0 { 1. } else { 2. },
                ]
            })
        })
        .collect();
    let (input, reads) = fixture(size, values);
    let input = Value::from_operation(input.domain(), Some(input), TiledSquare);
    let map = Mapping {
        start: [0.; 2],
        axes: [[1024., 0.], [0., 128.]],
    };
    let region = Rect::new([0, 0], [1, 1]);
    let root = reconstruct_mapped(input.clone(), output(map, region), map).unwrap();
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let evaluation = context
        .request(
            root.clone(),
            Region {
                bounds: root.domain().finite().unwrap(),
                grid: root.domain().grid,
            },
            Tiling { tile: [1, 1] },
        )
        .unwrap();
    let contributions = root
        .regions_for(&input, region, Tiling { tile: [1, 1] })
        .unwrap();
    assert!(
        contributions.len() > 1,
        "the aperture naturally spans multiple source contributions"
    );
    assert!(
        reads.lock().unwrap().is_empty(),
        "describing input regions performs no IO"
    );

    for delivery in ["materialize", "read", "sink"] {
        reads.lock().unwrap().clear();
        let actual = match delivery {
            "materialize" => materialize(root.clone(), [1, 1]),
            "read" => {
                let mut actual = Vec::new();
                context
                    .read(
                        &queue,
                        &evaluation,
                        || false,
                        |region, pixels| {
                            assert_eq!(region, evaluation.region().bounds);
                            actual.extend_from_slice(pixels);
                            Ok(())
                        },
                    )
                    .unwrap()
                    .unwrap();
                actual
            }
            _ => {
                let pixels = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 16,
                    usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let deliveries = std::cell::Cell::new(0);
                let submitted = std::cell::Cell::new(0);
                context
                    .evaluate_with(
                        &queue,
                        &evaluation,
                        || false,
                        Sink {
                            encode: |encoder: &mut wgpu::CommandEncoder,
                                     image: PlannedImage,
                                     input: &wgpu::Buffer| {
                                assert_eq!(image.region, evaluation.region().bounds);
                                encoder.copy_buffer_to_buffer(input, 0, &pixels, 0, 16);
                                deliveries.set(deliveries.get() + 1);
                                Ok(())
                            },
                            submitted: || submitted.set(submitted.get() + 1),
                        },
                    )
                    .unwrap()
                    .unwrap();
                assert_eq!(deliveries.get(), 1);
                assert_eq!(
                    submitted.get(),
                    1,
                    "the caller must be able to arm its readback after submission"
                );
                crate::evaluation_gpu::read_rgba32f(&device, &queue, &pixels)
            }
        };
        assert_eq!(actual.len(), 1);
        for (a, b) in actual[0][..3].iter().zip([5., 4., 16.]) {
            assert!(
                (*a - b).abs() < 2e-5,
                "{delivery}: mean(square) is not square(mean): {actual:?}"
            );
        }
        assert_eq!(actual[0][3], 11.);
        let reads = reads.lock().unwrap();
        assert!(
            reads.len() > 1,
            "{delivery}: the fixture must use streamed source units"
        );
        assert!(reads.iter().all(|r| r.width <= 512 && r.height <= 128));
        assert_eq!(
            reads
                .iter()
                .map(|r| u64::from(r.width) * u64::from(r.height))
                .sum::<u64>(),
            1024 * 128
        );
    }
    reads.lock().unwrap().clear();
    assert!(
        context
            .read(
                &queue,
                &evaluation,
                || !reads.lock().unwrap().is_empty(),
                |_, _| panic!("cancelled production must not deliver a result"),
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reads.lock().unwrap().len(),
        1,
        "cancellation must stop during bounded production"
    );
}

#[test]
fn stopping_streamed_reconstruction_after_submission_leaves_the_sink_unwritten() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wgpu::util::DeviceExt;

    let size = [1024, 512];
    let (input, reads) = fixture(size, vec![[2., -3., 4., 1.]; 1024 * 512]);
    let mapping = Mapping {
        start: [0.; 2],
        axes: [[1024., 0.], [0., 512.]],
    };
    let bounds = [0, 0, 1, 1].into();
    let domain = output(mapping, bounds);
    // Force an upstream GPU/CPU boundary so the first submission cannot also process the whole aperture.
    let root = reconstruct_mapped(cpu_boundary(input), domain, mapping).unwrap();
    assert_eq!(materialize(root.clone(), [1, 1]), [[2., -3., 4., 9.]]);
    let full_reads = std::mem::take(&mut *reads.lock().unwrap());
    assert!(
        full_reads.len() > 1,
        "control: the aperture must process multiple contributions"
    );

    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let evaluation = context
        .request(
            root,
            Region {
                bounds,
                grid: domain.grid,
            },
            Tiling { tile: [1, 1] },
        )
        .unwrap();
    let reads_at_stop = Arc::new(AtomicUsize::new(0));
    let request_stop = reads_at_stop.clone();
    let observed_reads = reads.clone();
    let observation = queue.observe_submissions(move || {
        let count = observed_reads.lock().unwrap().len();
        if count > 0 {
            let _ = request_stop.compare_exchange(0, count, Ordering::SeqCst, Ordering::SeqCst);
        }
    });
    let output = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cancelled reconstruction sink sentinel"),
        contents: bytemuck::cast_slice(&[[1234f32; 4]]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
    });
    let submitted = std::cell::Cell::new(false);
    let sink = Sink {
        encode: |encoder: &mut wgpu::CommandEncoder, _: PlannedImage, pixels: &wgpu::Buffer| {
            encoder.copy_buffer_to_buffer(pixels, 0, &output, 0, 16);
            Ok(())
        },
        submitted: || submitted.set(true),
    };
    assert!(
        context
            .evaluate_with(
                &queue,
                &evaluation,
                || reads_at_stop.load(Ordering::SeqCst) != 0,
                sink
            )
            .unwrap()
            .is_none()
    );
    let acquired = reads.lock().unwrap();
    let at_stop = reads_at_stop.load(Ordering::SeqCst);
    assert!(
        at_stop > 0 && at_stop < full_reads.len(),
        "stop after an upstream submission, not after all {} contributions: {at_stop}",
        full_reads.len()
    );
    assert_eq!(*acquired, full_reads[..at_stop]);
    assert!(!submitted.get());
    drop(acquired);
    drop(observation);
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, &output),
        [[1234.; 4]]
    );
}

#[test]
fn streamed_diamond_excludes_zero_area_corners_and_bounds_do_not_replace_its_polygon() {
    let size = [512, 512];
    let mut values = vec![[-2., 3., 5., 1.]; 512 * 512];
    for y in 0..32 {
        for x in 0..32 {
            for (x, y) in [(x, y), (511 - x, y), (x, 511 - y), (511 - x, 511 - y)] {
                values[y * 512 + x] = [9999.; 4];
                values[y * 512 + x][3] = 4.;
            }
        }
    }
    values[254 * 512] = [9999., 9999., 9999., 2.]; // touches only one diamond vertex
    let (input, reads) = fixture(size, values);
    let map = Mapping {
        start: [256., 0.],
        axes: [[256., 256.], [-256., 256.]],
    };
    let actual = materialize(
        reconstruct_mapped(input, output(map, [0, 0, 1, 1].into()), map).unwrap(),
        [1, 1],
    );
    assert!(reads.lock().unwrap().len() > 1);
    assert_eq!(
        actual[0][3], 9.,
        "only positive-area contributions supply flags"
    );
    for (a, b) in actual[0][..3].iter().zip([-2., 3., 5.]) {
        assert!((*a - b).abs() < 2e-5, "{actual:?}");
    }
}

#[test]
fn streamed_source_units_keep_real_neighbours_for_an_upstream_spatial_operation() {
    let mut values = vec![[0., -2., 4., 1.]; 512 * 256];
    values[128 * 512 + 256][0] = 131_072.;
    let (input, reads) = fixture([512, 256], values);
    let input = gaussian::blur(input, 1.).unwrap();
    let input = cpu_boundary(input);
    let map = Mapping {
        start: [0.; 2],
        axes: [[512., 0.], [0., 256.]],
    };
    let actual = materialize(
        reconstruct_mapped(input, output(map, [0, 0, 1, 1].into()), map).unwrap(),
        [1, 1],
    );
    // The isolated interior impulse keeps its mass under a unit-sum blur, across source units.
    for (a, b) in actual[0][..3].iter().zip([1., -2., 4.]) {
        assert!((*a - b).abs() < 2e-5, "{actual:?}");
    }
    assert_eq!(actual[0][3], 9.);
    let reads = reads.lock().unwrap();
    assert!(reads.len() > 1);
    assert!(
        reads
            .iter()
            .all(|r| r.width <= SOURCE_TILE[0] + 8 && r.height <= SOURCE_TILE[1] + 8)
    );
}

#[test]
fn mean_differences_can_overflow_without_overflowing_the_representable_mean() {
    let (input, _) = fixture(
        [2, 1],
        vec![
            [f32::MAX, f32::MAX, 1e-20, 1.],
            [-f32::MAX, f32::MAX, 1e-20, 2.],
        ],
    );
    let map = Mapping {
        start: [0.; 2],
        axes: [[2., 0.], [0., 1.]],
    };
    let actual = materialize(
        reconstruct_mapped(input, output(map, [0, 0, 1, 1].into()), map).unwrap(),
        [1, 1],
    );
    assert_eq!(actual, vec![[0., f32::MAX, 1e-20, 11.]]);
}

#[test]
fn streamed_reconstruction_keeps_signed_hdr_means_and_failure_markers() {
    let size = [128, 64];
    let values: Vec<_> = (0..8192)
        .map(|i| {
            [
                if i % 2 == 0 { 2e36 } else { -1e36 },
                -3e35,
                4e36,
                if i == 300 {
                    -2.
                } else if i == 400 {
                    -7.
                } else {
                    2.
                },
            ]
        })
        .collect();
    let (input, _) = fixture(size, values);
    let map = Mapping {
        start: [0.; 2],
        axes: [[128., 0.], [0., 64.]],
    };
    let actual = materialize(
        reconstruct_mapped(input, output(map, [0, 0, 1, 1].into()), map).unwrap(),
        [1, 1],
    );
    for (a, b) in actual[0][..3].iter().zip([5e35_f32, -3e35, 4e36]) {
        assert!(a.is_finite() && ((*a - b) / b).abs() < 2e-5, "{actual:?}");
    }
    assert_eq!(actual[0][3], -7.);
}

#[test]
fn invalid_addressing_rejects_before_io_and_valid_neighbourhoods_propagate_source_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Unreadable(Arc<AtomicUsize>);
    impl Source for Unreadable {
        fn domain(&self) -> Domain {
            Domain {
                bounds: Some(Rect::new([0; 2], [100_000; 2])),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }
        fn read(&self, _: Rect) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(Error::Gpu("unexpected source IO".into()).into())
        }
    }

    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    for (sigma, expected) in [
        (100., Error::Gpu("unexpected source IO".into())),
        (
            20_000.,
            Error::InvalidParameter("evaluation raster exceeds GPU cell addressing"),
        ),
    ] {
        let input = gaussian::blur(source(Arc::new(Unreadable(reads.clone()))), sigma).unwrap();
        let domain = Domain {
            bounds: Some(Rect::new([50_000; 2], [16; 2])),
            ..input.domain()
        };
        let root = reconstruct_complete(input, domain).unwrap();
        let evaluation = context
            .request(
                root,
                Region {
                    bounds: domain.finite().unwrap(),
                    grid: domain.grid,
                },
                Tiling { tile: [16; 2] },
            )
            .unwrap();
        let result = context.read(
            &queue,
            &evaluation,
            || false,
            |_, _| panic!("inadmissible neighbourhood delivered"),
        );
        let correct = match (&result, &expected) {
            (Err(crate::evaluation::Error::Gpu(actual)), Error::Gpu(expected)) => {
                actual == expected
            }
            (
                Err(crate::evaluation::Error::InvalidParameter(actual)),
                Error::InvalidParameter(expected),
            ) => actual == expected,
            _ => false,
        };
        assert!(correct, "{result:?}");
        assert_eq!(reads.swap(0, Ordering::Relaxed), usize::from(sigma == 100.));
    }
}

#[test]
fn a_normal_reduction_executes_without_a_per_request_byte_allowance() {
    let (input, reads) = fixture([128, 64], vec![[1., -2., 3., 8.]; 128 * 64]);
    let map = Mapping {
        start: [0.; 2],
        axes: [[128., 0.], [0., 64.]],
    };
    let root = reconstruct_mapped(input, output(map, [0, 0, 1, 1].into()), map).unwrap();
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let request = super::request(&context, root, [1, 1]);
    let image = super::materialize(&context, &queue, request, ImageBacking::Buffer);
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, image.as_buffer().unwrap()),
        vec![[1., -2., 3., 8.]]
    );
    assert_eq!(*reads.lock().unwrap(), vec![Rect::new([0, 0], [128, 64])]);
}

#[test]
fn reflected_fractional_streaming_extends_real_edges_and_addresses_nonzero_tiled_outputs() {
    let size = [2048, 1040];
    let (input, reads) = fixture(
        size,
        (0..1040)
            .flat_map(|y| {
                (0..2048).map(move |x| {
                    [
                        x as f32 / 16. - 64.,
                        y as f32 / 16. - 32.,
                        (x * y) as f32 / 32768.,
                        1.,
                    ]
                })
            })
            .collect(),
    );
    let region: Rect = [7, 9, 3, 2].into();
    let map = Mapping {
        start: [(132.4 + 7. * 45.2) * 16., (-3.25 - 9. * 40.3) * 16.],
        axes: [[-45.2 * 16., 0.], [0., 40.3 * 16.]],
    };
    let root = reconstruct_mapped(input, output(map, region), map).unwrap();
    let whole = materialize(root.clone(), [3, 2]);
    let tiles = materialize(root, [1, 1]);
    assert!(reads.lock().unwrap().len() > 2);
    // Integral of the unit-cell staircase, including constant extension outside the source.
    let integral = |t: f64, n: f64| {
        let u = t.clamp(0., n);
        let k = u.floor();
        k * (k - 1.) / 2. + k * (u - k) + (n - 1.) * (t - n).max(0.)
    };
    let mean =
        |a: f64, b: f64, n: f64| (integral(a.max(b), n) - integral(a.min(b), n)) / (a - b).abs();
    for image in [&whole, &tiles] {
        for (i, p) in image.iter().enumerate() {
            let x = i % 3;
            let y = i / 3;
            let mx = mean(
                (132.4 - x as f64 * 45.2) * 16.,
                (132.4 - (x + 1) as f64 * 45.2) * 16.,
                2048.,
            ) / 16.;
            let my = mean(
                (-3.25 + y as f64 * 40.3) * 16.,
                (-3.25 + (y + 1) as f64 * 40.3) * 16.,
                1040.,
            ) / 16.;
            assert_eq!(p[3], 9.);
            for (a, b) in p[..3].iter().zip([mx - 64., my - 32., mx * my / 128.]) {
                assert!(
                    (f64::from(*a) - b).abs() < 3e-4,
                    "pixel={i} actual={p:?} expected={b}"
                );
            }
        }
    }
}

struct PlanningSource;

impl Source for PlanningSource {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(Rect::new([0, 0], [1024, 1024])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("oblique read packing witness"))
    }

    fn read(&self, _: Rect) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        panic!("planning must not acquire source pixels")
    }
}

#[test]
fn oblique_reconstruction_bounds_read_count_by_source_tiles_instead_of_edge_steps() {
    for degrees in [-3_f64, 3.] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let map = Mapping {
            start: [128., 128.],
            axes: [[640. * cos, 640. * sin], [-640. * sin, 640. * cos]],
        };
        let region = Rect::new([0, 0], [1, 1]);
        let input = source(Arc::new(PlanningSource));
        let root = reconstruct_mapped(input.clone(), output(map, region), map).unwrap();
        let reads = root
            .regions_for(&input, region, Tiling { tile: [1, 1] })
            .unwrap();

        assert!(reads.len() > 1, "exercise bounded source partitioning");
        // The ~673-cell-wide footprint fits within two 512-wide columns and
        // eight 128-high rows, independently of its many sloping edge steps.
        assert!(reads.len() <= 16, "degrees={degrees} reads={reads:?}");
        assert!(
            reads
                .iter()
                .all(|read| read.width <= 512 && read.height <= 128),
            "degrees={degrees} reads={reads:?}"
        );
    }
}

#[test]
fn an_enclosing_source_read_does_not_give_unused_diamond_corners_area_or_flags() {
    let size = [128, 128];
    let mut values = vec![[-2., 3., 5., 1.]; 128 * 128];
    for y in 0..8 {
        for x in 0..8 {
            for (x, y) in [(x, y), (127 - x, y), (x, 127 - y), (127 - x, 127 - y)] {
                values[y * 128 + x] = [9999., 9999., 9999., 4.];
            }
        }
    }
    let (input, reads) = fixture(size, values);
    let map = Mapping {
        start: [64., 0.],
        axes: [[64., 64.], [-64., 64.]],
    };
    let actual = materialize(
        reconstruct_mapped(input, output(map, [0, 0, 1, 1].into()), map).unwrap(),
        [1, 1],
    );

    assert_eq!(
        *reads.lock().unwrap(),
        [Rect::new([0, 0], size)],
        "one admitted window intentionally acquires the unused corners"
    );
    assert_eq!(actual[0][3], 9., "unused corner flags must not contribute");
    for (actual, expected) in actual[0][..3].iter().zip([-2., 3., 5.]) {
        assert!((actual - expected).abs() < 2e-5, "{actual:?}");
    }
}

#[test]
fn traversal_hints_do_not_change_the_completed_reconstruction_identity() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 8 << 20,
        },
    );
    let scope = context.materializations();
    let (input, reads) = fixture([512, 257], vec![[2.5, -1.25, 10_000., 1.]; 512 * 257]);
    let map = Mapping {
        start: [0.; 2],
        axes: [[512., 0.], [0., 257.]],
    };
    let region = Rect::new([0, 0], [1, 1]);
    let domain = output(map, region);
    let root = || reconstruct_mapped(input.clone(), domain, map).unwrap();
    let gate = queue.clone();
    let submissions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = submissions.clone();
    let _submissions_observation = gate.observe_submissions(move || {
        observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    let acquire = |tile| {
        pollster::block_on(
            context
                .materialize(
                    &queue,
                    &scope,
                    context
                        .request(
                            root(),
                            Region {
                                bounds: region,
                                grid: domain.grid,
                            },
                            Tiling { tile },
                        )
                        .unwrap(),
                    ImageFormat::Rgba32Float,
                    ImageBacking::Buffer,
                )
                .unwrap(),
        )
        .unwrap()
    };
    let first = acquire([1, 1]);
    let acquired = reads.lock().unwrap().len();
    assert!(
        acquired > 1,
        "the first calculation must really use bounded source contributions"
    );
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, first.as_buffer().unwrap()),
        vec![[2.5, -1.25, 10_000., 9.]]
    );
    submissions.store(0, std::sync::atomic::Ordering::Relaxed);
    let second = acquire([256, 256]);
    assert_eq!(
        first.identity, second.identity,
        "traversal shape is not calculation identity"
    );
    assert_eq!(first.descriptor, second.descriptor);
    assert_eq!(
        reads.lock().unwrap().len(),
        acquired,
        "the changed traversal hint must not reacquire source inputs"
    );
    assert_eq!(
        submissions.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "different execution partitions must consume completed pixels without GPU recomputation"
    );
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, second.as_buffer().unwrap()),
        vec![[2.5, -1.25, 10_000., 9.]]
    );
    assert_eq!(
        reads.lock().unwrap().len(),
        acquired,
        "cache reuse must not repeat original source acquisition"
    );
}
