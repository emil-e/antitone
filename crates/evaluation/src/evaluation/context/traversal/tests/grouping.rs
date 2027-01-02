use super::*;

struct Indexed(CellRegion);
impl Source for Indexed {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(self.0),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(("indexed", self.0)))
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right())
                    .map(move |x| [x as f32, y as f32, if x < 512 { -2. } else { 2. }, 4.])
            })
            .collect())
    }
}

struct TwoTaps;

impl Operation for TwoTaps {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("two taps"))
    }

    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, output.expanded([512, 0], None)?)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        let input = inputs[0].request(self.reads(output)?[0].region)?;
        value::Calculation::new(
            domain,
            output,
            vec![value::Calculation::input(input)],
            value::Operation::new(
                "two taps",
                (),
                "fn pixel(p: vec2i, g: vec2f) -> vec4f {
                    return 0.5 * (input_0(p - vec2i(512, 0)) + input_0(p + vec2i(512, 0)));
                }",
                "pixel",
                value::Access::Neighborhood,
            ),
        )
        .map(Some)
    }
}

#[test]
fn host_stream_shares_neighbourhoods_and_matches_independent_readbacks() {
    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    let bounds = CellRegion::new([0, 0], [2048, 1024]);
    let image = overlapping(&context, bounds).image().clone();
    let mut expected = Vec::new();
    let mut separate = 0;
    for region in tiled_units(bounds, [512; 2]).unwrap() {
        let request = Demand::region(image.clone(), region).unwrap();
        let work = context
            .read(
                &queue,
                &request,
                || false,
                |block, values| {
                    assert_eq!(block, region);
                    expected.extend_from_slice(values);
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        separate += work.source_cells;
    }
    let mut cursor = 0;
    let work = context
        .read(
            &queue,
            &Demand::full(image).unwrap(),
            || false,
            |_, pixels| {
                assert_eq!(pixels, &expected[cursor..cursor + pixels.len()]);
                cursor += pixels.len();
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(cursor, expected.len());
    assert!(work.source_cells < separate);
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn overlapping_patches_share_pixels_without_acquiring_the_gap_to_another_patch() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let source = value::source(Arc::new(Indexed(CellRegion::new([-10, 2], [400, 8]))));
    let regions = [-10, 300, -6].map(|x| CellRegion::new([x, 2], [8, 8]));
    let demands = regions.map(|region| Demand::region(source.clone(), region).unwrap());
    let mut visits = [0; 3];
    let work = context
        .read_many(
            &queue,
            &demands,
            || false,
            |i, region, pixels| {
                assert_eq!(region, regions[i]);
                for y in region.y..region.bottom() {
                    for x in region.x..region.right() {
                        assert_eq!(pixels[region.index([x, y])], [x as f32, y as f32, -2., 4.]);
                    }
                }
                visits[i] += pixels.len();
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(visits, [64; 3]);
    assert_eq!(work.source_cells, (12 + 8) * 8);
    assert_eq!(work.submissions, 2);
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn patch_fallback_precedes_delivery_and_never_replays_a_failed_callback() {
    struct Small(Indexed, std::sync::atomic::AtomicUsize);
    use std::sync::atomic::Ordering;
    impl Source for Small {
        fn domain(&self) -> Domain {
            self.0.domain()
        }
        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
            if region.width > 8 {
                self.1.fetch_add(1, Ordering::Relaxed);
                return Err(Error::GpuOutOfMemory("combined patch".into()));
            }
            self.0.read(region)
        }
    }
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let limited = Arc::new(Small(
        Indexed(CellRegion::new([0, 0], [12, 8])),
        Default::default(),
    ));
    let source = value::source(limited.clone());
    let patches =
        [0, 4].map(|x| Demand::region(source.clone(), CellRegion::new([x, 0], [8, 8])).unwrap());
    let mut visits = Vec::new();
    context
        .read_many(
            &queue,
            &patches,
            || false,
            |i, _, _| {
                visits.push(i);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(limited.1.load(Ordering::Relaxed), 1);
    assert_eq!(visits, [0, 1]);

    let error = Error::GpuOutOfMemory("consumer".into());
    let mut attempts = 0;
    let result = context.read_many(
        &queue,
        &[patches[0].clone(), patches[0].clone()],
        || false,
        |_, _, _| {
            attempts += 1;
            Err(error.clone())
        },
    );
    assert_eq!(result.unwrap_err(), error);
    assert_eq!(attempts, 1);
}

#[test]
fn scanline_workspace_clips_bands_and_preserves_a_signed_region() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let bounds = CellRegion::new([-15, 13], [1049, 9]);
    let demand = Demand::full(value::source(Arc::new(Indexed(bounds)))).unwrap();
    assert!(
        context
            .scanlines(&queue, demand.clone(), 0, || Ok(()))
            .is_err()
    );
    let mut stream = context.scanlines(&queue, demand, 4, || Ok(())).unwrap();
    assert!(stream.band_height() <= 4);
    let mut seen = vec![0; 1049 * 9];
    let mut top = bounds.y;
    let mut remaining = bounds.width * stream.band_height();
    while let Some(region) = stream.next_region() {
        assert_eq!(stream.next_region(), Some(region));
        assert!(bounds.contains_region(region));
        assert!(region.y >= top && region.bottom() <= top + stream.band_height() as i32);
        stream
            .deliver(
                Sink {
                    encode: |_: &mut wgpu::CommandEncoder, r: CellRegion, _: &wgpu::Buffer| {
                        assert_eq!(region, r);
                        for y in r.y..r.bottom() {
                            for x in r.x..r.right() {
                                seen[bounds.index([x, y])] += 1;
                            }
                        }
                        Ok(())
                    },
                    submitted: || {},
                },
                Default::default(),
            )
            .unwrap();
        remaining -= region.width * region.height;
        if remaining == 0 {
            top += stream.band_height() as i32;
            remaining = bounds.width
                * stream
                    .band_height()
                    .min((bounds.bottom() - top).max(0) as u32);
        }
    }
    assert!(seen.iter().all(|&count| count == 1));
}

fn overlapping(context: &Context, bounds: CellRegion) -> Demand {
    let source = value::source(Arc::new(Indexed(bounds.expanded([512, 0], None).unwrap())));
    taps_request(context, bounds, source)
}

fn taps_request(context: &Context, bounds: CellRegion, source: Value) -> Demand {
    let domain = Domain {
        bounds: Some(bounds),
        ..source.domain()
    };
    let taps = Value::from_operation(domain, [source], TwoTaps).for_reuse();
    let root = value::pointwise(
        taps,
        value::Operation::new(
            "double",
            (),
            "fn pixel(p: vec2i, g: vec2f, a: vec4f) -> vec4f { return a * 2.; }",
            "pixel",
            value::Access::Pointwise,
        ),
    )
    .unwrap();
    context
        .request(
            root,
            Region {
                bounds,
                grid: domain.grid,
            },
            Tiling { tile: [512; 2] },
        )
        .unwrap()
}

fn deliver(
    traversal: &mut Scanlines<'_, impl Fn() -> Result<(), Error>>,
    region: CellRegion,
) -> Result<WorkCounts, Error> {
    let device = traversal.run.context.device();
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    assert_eq!(traversal.next_region(), Some(region));
    let counts = traversal.deliver(
        Sink {
            encode: |encoder: &mut wgpu::CommandEncoder, delivered, pixels: &wgpu::Buffer| {
                assert_eq!(region, delivered);
                encoder.copy_buffer_to_buffer(
                    pixels,
                    u64::from(region.width) * u64::from(region.height) * 16 - 16,
                    &output,
                    0,
                    16,
                );
                Ok(())
            },
            submitted: || output.map_async(wgpu::MapMode::Read, .., |result| result.unwrap()),
        },
        BlockProbe::default(),
    )?;
    let mapped = output.get_mapped_range(..).unwrap();
    assert_eq!(
        bytemuck::cast_slice::<u8, f32>(&mapped),
        [
            2. * (region.right() - 1) as f32,
            2. * (region.bottom() - 1) as f32,
            if region.right() <= 1024 { 0. } else { 4. },
            8.,
        ]
    );
    Ok(counts)
}

#[test]
fn shared_work_survives_without_retention_and_stops_at_the_group_boundary() {
    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    let bounds = CellRegion::new([0, 0], [1920, 1280]);
    let request = overlapping(&context, bounds);
    let regions = [0, 1024]
        .map(|x| CellRegion::new([x, 0], [(1920 - x as u32).min(1024), 1024]))
        .into_iter()
        .flat_map(|group| tiled_units(group, [512; 2]).unwrap())
        .collect::<Vec<_>>();
    let mut traversal = context.scanlines(&queue, request, 1024, || Ok(())).unwrap();
    for group in regions.chunks(4) {
        let first = deliver(&mut traversal, group[0]).unwrap();
        assert_eq!(
            first.source_cells,
            u64::from(group[1].right() as u32 - group[0].x as u32 + 1024) * 1024
        );
        let shared = Arc::downgrade(&traversal.shared.as_ref().unwrap().reusable[0].image);
        for &region in &group[1..] {
            assert_eq!(deliver(&mut traversal, region).unwrap().source_cells, 0);
        }
        assert_eq!(context.retained_bytes(), 0);
        assert!(
            shared.upgrade().is_none(),
            "last consumer kept the previous group live"
        );
    }
}

#[test]
fn partitioned_inputs_start_incrementally_then_share_later_windows() {
    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    let bounds = CellRegion::new([0, 0], [2048, 1024]);
    let input = bounds.expanded([512, 0], None).unwrap();
    let source = value::source(Arc::new(Indexed(input)));
    let identity = value::pointwise(
        source,
        value::Operation::new(
            "identity",
            (),
            "fn pixel(p: vec2i, g: vec2f, a: vec4f) -> vec4f { return a; }",
            "pixel",
            value::Access::Pointwise,
        ),
    )
    .unwrap();
    let units = crate::evaluation::test_support::partitioned(identity, [512; 2]);
    let request = taps_request(&context, bounds, units);
    for limit in [0, (2048 * 1024 * 16) - 1] {
        context.set_retention_limit(limit);
        let mut traversal = context
            .scanlines(&queue, request.clone(), 1024, || Ok(()))
            .unwrap();
        deliver(&mut traversal, CellRegion::new([0, 0], [512; 2])).unwrap();
        assert!(
            traversal.shared.is_some(),
            "share immediately without space for the input"
        );
    }
    context.evict_optional();
    context.set_retention_limit(128 << 20);
    let mut traversal = context.scanlines(&queue, request, 1024, || Ok(())).unwrap();
    let first = deliver(&mut traversal, CellRegion::new([0, 0], [512; 2])).unwrap();
    assert_eq!(first.source_cells, 1536 * 512);
    for origin in [[512, 0], [0, 512], [512, 512], [1024, 0]] {
        deliver(&mut traversal, CellRegion::new(origin, [512; 2])).unwrap();
    }
    assert!(traversal.shared.is_some());
    let next = deliver(&mut traversal, CellRegion::new([1536, 0], [512; 2])).unwrap();
    assert_eq!(next.source_cells, 0);
}

#[test]
fn cached_deliveries_are_not_recomputed_to_enlarge_a_request() {
    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    let bounds = CellRegion::new([0, 0], [2048, 1024]);
    let request = overlapping(&context, bounds);
    let [a, b, c, d] = [0, 512, 1024, 1536].map(|x| CellRegion::new([x, 0], [512; 2]));
    let scope = context.materializations();
    let prefix = request.image().unary_input().unwrap();
    let prime = |bounds| {
        let region = Region {
            bounds,
            grid: prefix.domain().grid,
        };
        let evaluation = context
            .request(prefix.clone(), region, Tiling { tile: [512; 2] })
            .unwrap();
        pollster::block_on(
            context
                .materialize(
                    &queue,
                    &scope,
                    evaluation,
                    ImageFormat::Rgba32Float,
                    ImageBacking::Buffer,
                )
                .unwrap(),
        )
        .unwrap()
    };
    let _live = prime(b);
    let mut traversal = context
        .scanlines(&queue, request.clone(), 512, || Ok(()))
        .unwrap();
    assert_eq!(deliver(&mut traversal, a).unwrap().source_cells, 1536 * 512);
    assert_eq!(deliver(&mut traversal, b).unwrap().source_cells, 0);
    assert_eq!(deliver(&mut traversal, c).unwrap().source_cells, 2048 * 512);
    assert_eq!(deliver(&mut traversal, d).unwrap().source_cells, 0);
    drop(traversal);

    // Together the two live pieces cover the combined operand. An extra
    // producer to assemble that coverage would only add a submission.
    let _other = prime(a);
    let mut traversal = context.scanlines(&queue, request, 512, || Ok(())).unwrap();
    for region in [a, b] {
        let (counts, measurements) =
            diagnostics::record(|| deliver(&mut traversal, region).unwrap());
        let (_, planning) = measurements
            .phases()
            .find(|(phase, _)| matches!(phase, diagnostics::Phase::Plan))
            .unwrap();
        assert_eq!(
            planning.calls, 1,
            "reuse the independent plan that ruled out sharing"
        );
        assert_eq!(counts.source_cells, 0);
        assert_eq!(counts.submissions, 1);
    }
}

#[test]
fn small_and_oversized_groups_keep_independent_deliveries() {
    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    for width in [1024, 2048] {
        let request = overlapping(
            &context,
            CellRegion::new([0, 0], [width, 512 * (width / 1024)]),
        );
        let mut traversal = context.scanlines(&queue, request, 512, || Ok(())).unwrap();
        if width == 2048 {
            let mut limits = device.limits();
            // The full group needs a 2048-wide source, each delivery only 1536.
            limits.max_storage_buffer_binding_size = 1536 * 512 * 16;
            let job = &mut traversal.run.evaluation.job;
            *job = job.clone().with_limits(limits);
        }
        for x in [0, 512] {
            assert_eq!(
                deliver(&mut traversal, CellRegion::new([x, 0], [512; 2]))
                    .unwrap()
                    .source_cells,
                1536 * 512
            );
        }
    }
}

#[test]
fn shared_reusable_images_can_supply_a_later_traversal() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    )
    .with_source_texture_limit(0);
    let request = overlapping(&context, CellRegion::new([0, 0], [2048, 1024]));
    let [a, b] = [0, 512].map(|x| CellRegion::new([x, 0], [512; 2]));
    let mut traversal = context
        .scanlines(&queue, request.clone(), 512, || Ok(()))
        .unwrap();
    assert_eq!(deliver(&mut traversal, a).unwrap().source_cells, 2048 * 512);
    assert_eq!(deliver(&mut traversal, b).unwrap().source_cells, 0);
    drop(traversal);
    let mut next = context
        .scanlines(
            &queue,
            Demand::region(request.image().clone(), b).unwrap(),
            512,
            || Ok(()),
        )
        .unwrap();
    assert_eq!(deliver(&mut next, b).unwrap().source_cells, 0);
}

#[test]
fn oversized_producer_allocation_falls_back_to_independent_reads() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Limited(Indexed, AtomicBool);
    impl Source for Limited {
        fn domain(&self) -> Domain {
            self.0.domain()
        }
        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
            if region.width > 1536 {
                self.1.store(true, Ordering::Relaxed);
                return Err(Error::GpuOutOfMemory("source strip".into()));
            }
            self.0.read(region)
        }
    }

    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    let bounds = CellRegion::new([0, 0], [2048, 1024]);
    let limited = Arc::new(Limited(
        Indexed(bounds.expanded([512, 0], None).unwrap()),
        AtomicBool::new(false),
    ));
    let request = taps_request(&context, bounds, value::source(limited.clone()));
    let order = [0, 512].map(|x| CellRegion::new([x, 0], [512; 2]));
    let mut traversal = context.scanlines(&queue, request, 512, || Ok(())).unwrap();
    for region in order {
        assert_eq!(
            deliver(&mut traversal, region).unwrap().source_cells,
            1536 * 512
        );
    }
    assert!(limited.1.load(Ordering::Relaxed));
}

#[test]
fn independent_retry_drains_the_resident_producer_before_allocating_again() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let request = overlapping(&context, CellRegion::new([512, 0], [2048, 1024]));
    let mut traversal = context.scanlines(&queue, request, 512, || Ok(())).unwrap();
    let mut counts = WorkCounts::default();
    let first = traversal.begin_window(&mut None, &mut counts).unwrap();
    let region = traversal.blocks.pop_front().unwrap();
    let output = traversal.shared.as_ref().unwrap().reusable[0].image.clone();
    let working = traversal.run.executor.working.clone();
    assert!(working.submitted_owns(&output));

    let mut attempts = 0;
    traversal
        .run
        .execute(
            region,
            first,
            &mut traversal.shared,
            None,
            |run, plan, started| {
                attempts += 1;
                if attempts == 1 {
                    return Err(Error::GpuOutOfMemory("consumer scratch".into()));
                }
                assert!(
                    !working.submitted_owns(&output),
                    "retry still owns the producer submission"
                );
                run.submit(
                    plan,
                    started,
                    Sink {
                        encode: |_: &mut wgpu::CommandEncoder,
                                 image: PlannedImage,
                                 _: &wgpu::Buffer| {
                            assert_eq!(image.region, region);
                            Ok(())
                        },
                        submitted: || {},
                    },
                    None,
                )
            },
        )
        .unwrap();
    assert_eq!(attempts, 2);
}

#[test]
fn a_consumer_allocation_error_does_not_replay_the_sink() {
    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    let request = overlapping(&context, CellRegion::new([0, 0], [2048, 1024]));
    let mut traversal = context.scanlines(&queue, request, 512, || Ok(())).unwrap();
    let mut attempts = 0;
    let error = Error::GpuOutOfMemory("destination".into());
    let result = traversal.deliver(
        Sink {
            encode: |_: &mut wgpu::CommandEncoder, _: CellRegion, _: &wgpu::Buffer| {
                attempts += 1;
                Err(error.clone())
            },
            submitted: || panic!("failed sink must not submit"),
        },
        BlockProbe::default(),
    );
    assert_eq!(result.unwrap_err(), error);
    assert_eq!(attempts, 1);
    let next = traversal.next_region().unwrap();
    assert_eq!(deliver(&mut traversal, next).unwrap_err(), error);
}

#[test]
fn cancellation_with_pending_consumers_does_not_resume_a_group() {
    let (device, queue) = crate::evaluation::test_device();
    let context =
        Context::new(&device, CachePolicy { generated_bytes: 0 }).with_source_texture_limit(0);
    let request = overlapping(&context, CellRegion::new([0, 0], [2048, 1024]));
    let [a, b] = [0, 512].map(|x| CellRegion::new([x, 0], [512; 2]));
    let stop = std::cell::Cell::new(false);
    let mut traversal = context
        .scanlines(&queue, request, 512, || {
            if stop.get() {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        })
        .unwrap();
    assert_eq!(deliver(&mut traversal, a).unwrap().source_cells, 2048 * 512);
    for cancel in [true, false] {
        stop.set(cancel);
        assert_eq!(deliver(&mut traversal, b).unwrap_err(), Error::Cancelled);
    }
}
