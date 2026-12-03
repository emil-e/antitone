use super::*;

#[test]
fn large_source_jobs_plan_tiles_lazily_without_reading_or_retaining_a_full_image() {
    struct Header;

    impl Source for Header {
        fn domain(&self) -> Domain {
            Domain {
                bounds: Some([0, 0, 11648, 8736].into()),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            }
        }

        fn read(&self, _: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
            panic!("planning must not acquire source pixels")
        }
    }

    struct Observed {
        inner: Arc<dyn Operation>,
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Operation for Observed {
        fn reads(&self, output: CellRegion) -> Result<Vec<crate::evaluation::Read>, Error> {
            self.inner.reads(output)
        }

        fn calculation(
            self: Arc<Self>,
            inputs: &[crate::evaluation::value::Value],
            domain: Domain,
            output: CellRegion,
            budget: Tiling,
        ) -> Result<Option<crate::evaluation::value::Calculation>, Error> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.inner
                .clone()
                .calculation(inputs, domain, output, budget)
        }
    }
    let root = source(Arc::new(Header));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let root = Value::from_operation(
        root.domain(),
        None,
        Observed {
            inner: root.operation().clone(),
            calls: calls.clone(),
        },
    );
    let job = Job::new(
        root.clone(),
        root.domain().finite().unwrap(),
        Tiling { tile: [512, 128] },
    )
    .unwrap();
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "job creation must not lower all source tiles"
    );
    let mut tiles = job.plans();
    let first = tiles.next().unwrap().unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!([first.region.width, first.region.height], [512, 128]);
    assert!(first.scheduled_bytes() <= 8 << 20);
    let second = tiles.next().unwrap().unwrap();
    assert_eq!(second.region.x, 512);
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
}
