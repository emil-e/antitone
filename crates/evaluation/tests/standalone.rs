use antitone_evaluation::evaluation::{
    CachePolicy, CellRegion, Context, DependencyFailure, Domain, Error, Function, Grid, Region,
    RetainedKey, Source, Tiling, Value, pointwise, source,
};
use std::sync::{Arc, Mutex};

struct Authored {
    calls: Mutex<Vec<CellRegion>>,
    fail: bool,
}

impl Source for Authored {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(CellRegion::new([2, 4], [8, 8])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("standalone coordinates"))
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        self.calls.lock().unwrap().push(region);
        if self.fail {
            return Err(Error::Dependency(DependencyFailure::new(
                std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "synthetic source refuse",
                ),
            )));
        }
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| [x as f32, -(y as f32), 0.5, 1.]))
            .collect())
    }
}

fn gpu() -> (wgpu::Device, antitone_gpu::submission::Queue) {
    pollster::block_on(async {
        let adapter = antitone_gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        antitone_gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    })
}

fn twice(input: Value) -> Value {
    pointwise(
        input,
        Function::new(
            "fn twice(p: vec4f, point: vec2f) -> vec4f { return vec4f(p.rgb * 2., p.a); }",
            "twice",
        ),
    )
}

#[test]
fn a_foreign_consumer_gets_bounded_pixels_from_its_declared_operation() {
    let (device, queue) = gpu();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let input = Arc::new(Authored {
        calls: Mutex::default(),
        fail: false,
    });
    let bounds = CellRegion::new([4, 6], [3, 2]);
    let grid = input.domain().grid;
    let evaluation = context
        .request(
            twice(source(input.clone())),
            Region { bounds, grid },
            Tiling { tile: [2, 1] },
        )
        .unwrap();

    let mut total = 0;
    context
        .read(
            &queue,
            &evaluation,
            || false,
            |region, actual| {
                assert!(bounds.contains_region(region));
                let expected = (region.y..region.bottom())
                    .flat_map(|y| {
                        (region.x..region.right())
                            .map(move |x| [2. * x as f32, -2. * y as f32, 1., 1.])
                    })
                    .collect::<Vec<_>>();
                assert_eq!(actual, expected);
                total += actual.len();
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(total, 6);
    let calls = input.calls.lock().unwrap();
    assert!(!calls.is_empty());
    assert!(calls.iter().all(|region| bounds.contains_region(*region)));
}

#[test]
fn cancellation_precedes_acquisition_and_foreign_failure_stays_typed() {
    use std::error::Error as _;

    let (device, queue) = gpu();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let input = Arc::new(Authored {
        calls: Mutex::default(),
        fail: true,
    });
    let bounds = CellRegion::new([4, 6], [2, 1]);
    let grid = input.domain().grid;
    let evaluation = context
        .request(
            twice(source(input.clone())),
            Region { bounds, grid },
            Tiling { tile: [2, 1] },
        )
        .unwrap();

    let read = |cancelled| {
        context.read(
            &queue,
            &evaluation,
            || cancelled,
            |_, _| panic!("a stopped or failed acquisition cannot deliver pixels"),
        )
    };
    assert!(read(true).unwrap().is_none());
    assert!(input.calls.lock().unwrap().is_empty());
    let error = read(false).unwrap_err();
    let cause = error
        .source()
        .unwrap()
        .downcast_ref::<std::io::Error>()
        .unwrap();
    assert_eq!(cause.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(*input.calls.lock().unwrap(), [bounds]);
}
