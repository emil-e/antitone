use super::*;

mod grouping;

#[test]
fn input_layouts_follow_uploads_and_deferred_calculations_across_blocks() {
    use crate::evaluation::{
        test_support::{block_mean, partitioned},
        tests::fixture,
    };
    let source = value::source(Arc::new(fixture()));
    let domain = source.domain();
    let bounds = domain.finite().unwrap();
    let deferred = partitioned(block_mean(source.clone(), domain, [1; 2]), [16; 2]);
    let mut layouts = InputLayoutChanges::default();
    let mut observe = |value, offset, size| {
        let region = CellRegion::new([bounds.x + offset, bounds.y], size);
        let plan = Plan::new(value, region, Tiling { tile: [32; 2] }).unwrap();
        layouts.observe(&plan);
        layouts.count()
    };
    assert_eq!(observe(source.clone(), 0, [24, 24]), 1);
    assert_eq!(observe(source.clone(), 24, [24, 24]), 1);
    assert_eq!(observe(deferred.clone(), 0, [20, 24]), 2);
    assert_eq!(observe(deferred.clone(), 20, [20, 24]), 2);
    assert_eq!(observe(deferred, 40, [20, 20]), 3);
    assert_eq!(observe(source, 0, [24, 24]), 4);
}

#[test]
fn bounded_delivery_preserves_pixels_and_drains_a_submitted_block_when_stopped() {
    use std::{cell::Cell, sync::mpsc};

    struct Indexed(CellRegion);
    impl Source for Indexed {
        fn domain(&self) -> Domain {
            Domain {
                bounds: Some(self.0),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }

        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
            Ok((region.y..region.bottom())
                .flat_map(|y| {
                    (region.x..region.right()).map(move |x| [x as f32, y as f32, -2., 4.])
                })
                .collect())
        }
    }

    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let full = CellRegion::new([0, 0], [4, 2]);
    let root = value::source(Arc::new(Indexed(full)));
    let request = context
        .request(
            root.clone(),
            Region {
                bounds: full,
                grid: root.domain().grid,
            },
            Tiling { tile: [2, 1] },
        )
        .unwrap();
    let stopped_once = Cell::new(false);
    let interruption = Error::Dependency(DependencyFailure::new(std::io::Error::new(
        std::io::ErrorKind::BrokenPipe,
        "output consumer stopped",
    )));
    let mut traversal = context
        .traversal(&queue, request, || {
            if stopped_once.replace(false) {
                Err(interruption.clone())
            } else {
                Ok(())
            }
        })
        .unwrap();

    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 32,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    // Consumer order is deliberately not raster order.
    for (region, stop) in [([2, 1, 2, 1].into(), false), ([0, 0, 2, 1].into(), true)] {
        let (send, receive) = mpsc::channel();
        let (result, timing) = diagnostics::record(|| {
            traversal.deliver(
                region,
                Sink {
                    encode: |encoder: &mut wgpu::CommandEncoder,
                             delivered,
                             pixels: &wgpu::Buffer| {
                        assert_eq!(region, delivered);
                        encoder.copy_buffer_to_buffer(pixels, 0, &output, 0, 32);
                        Ok(())
                    },
                    submitted: || {
                        let send = send.clone();
                        output.map_async(wgpu::MapMode::Read, .., move |result| {
                            let _ = send.send(result);
                        });
                        stopped_once.set(stop);
                    },
                },
                BlockProbe::default(),
            )
        });
        if stop {
            assert_eq!(result.unwrap_err(), interruption);
        } else {
            assert_eq!(result.unwrap().submissions, 1);
        }
        for (phase, timing) in timing.phases() {
            if matches!(
                phase,
                diagnostics::Phase::Plan
                    | diagnostics::Phase::Submit
                    | diagnostics::Phase::DeviceWait
            ) {
                assert_eq!(timing.calls, 1);
            }
        }
        // No polling from the sink: even a stopped delivery drains its submitted readback.
        receive.try_recv().unwrap().unwrap();
        let mapped = output.get_mapped_range(..).unwrap();
        let pixels: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
        let x = region.x as f32;
        let y = region.y as f32;
        assert_eq!(pixels, [[x, y, -2., 4.], [x + 1., y, -2., 4.]]);
        drop(mapped);
        output.unmap();
    }

    let result = traversal.deliver(
        [0, 0, 2, 1].into(),
        Sink {
            encode: |_: &mut wgpu::CommandEncoder, _: CellRegion, _: &wgpu::Buffer| {
                panic!("a stopped traversal cannot deliver again")
            },
            submitted: || panic!("a stopped traversal cannot submit again"),
        },
        BlockProbe::default(),
    );
    let latched = result.unwrap_err();
    assert_eq!(latched, interruption);
    let cause = std::error::Error::source(&latched)
        .unwrap()
        .downcast_ref::<std::io::Error>()
        .unwrap();
    assert_eq!(cause.kind(), std::io::ErrorKind::BrokenPipe);
}
