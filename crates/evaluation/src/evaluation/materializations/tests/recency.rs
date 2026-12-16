use super::*;

struct Leaf(u32);
impl Operation for Leaf {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(self.0))
    }
    fn reads(&self, _: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(Vec::new())
    }
}
struct Forward;
impl Operation for Forward {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("forward recency fixture"))
    }
    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, output)])
    }
}
fn domain() -> Domain {
    Domain {
        bounds: Some(CellRegion::new([0, 0], [8, 1])),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    }
}
fn value(id: u32) -> Value {
    Value::from_operation(domain(), [], Leaf(id))
}
fn store(bytes: u64) -> Materializations {
    Materializations::new(Arc::default(), cache::Allowance::new(bytes))
}
fn publish(scope: &Materializations, value: &Value, region: CellRegion) -> Image<ImageLayout> {
    let image = Image {
        identity: value.output(region).unwrap().identity().unwrap().clone(),
        descriptor: Arc::new(ImageLayout {
            domain: value.domain(),
            region,
            format: ImageFormat::Rgba32Float,
            backing: ImageBacking::Host,
        }),
        image: ImageValue::host(vec![
            [3., -2., 1., 0.];
            (region.width * region.height) as usize
        ]),
    };
    scope.publish(&image, true);
    image
}
fn retained(scope: &Materializations, value: &Value, region: CellRegion) -> bool {
    let key = value.output(region).unwrap().identity().unwrap().clone();
    scope.0.entries.lock().unwrap().ordered().any(|(_, entry)| {
        entry.key == key
            && entry
                .descriptor
                .downcast_ref::<ImageLayout>()
                .is_some_and(|l| l.region == region)
            && entry.retained.is_some()
    })
}

#[test]
fn discovery_does_not_promote_candidates_but_selected_use_does() {
    let left = CellRegion::new([0, 0], [4, 1]);
    let right = CellRegion::new([4, 0], [4, 1]);
    for use_selected in [false, true] {
        let scope = store(128);
        let input = value(1);
        drop(publish(&scope, &input, left));
        drop(publish(&scope, &input, right));
        let key = input.output(left).unwrap().identity().unwrap().clone();
        let candidates = scope.ready::<ImageLayout>(&key);
        let selected = candidates
            .iter()
            .find(|i| i.descriptor.region == left)
            .unwrap();
        if use_selected {
            scope.used(&selected.image);
        }
        drop(candidates);
        drop(publish(&scope, &value(2), left));
        assert_eq!(retained(&scope, &input, left), use_selected);
        assert_eq!(retained(&scope, &input, right), !use_selected);
    }
}

#[test]
fn reading_a_cached_result_promotes_it_but_not_its_inputs() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 192,
        },
    );
    let scope = context.materializations();
    scope.set_retention_enabled(true);
    let region = CellRegion::new([0, 0], [4, 1]);
    let upstream = value(1);
    let unrelated = value(2);
    let root = Value::from_operation(domain(), [upstream.clone()], Forward);
    drop(publish(&scope, &root, region));
    drop(publish(&scope, &upstream, region));
    drop(publish(&scope, &unrelated, region));
    let evaluation = context
        .request(
            root.clone(),
            Region {
                bounds: region,
                grid: domain().grid,
            },
            Tiling { tile: [4, 1] },
        )
        .unwrap();
    let mut blocks = 0;
    context
        .read(
            &queue,
            &evaluation,
            || false,
            |block, pixels| {
                assert_eq!(block, region);
                assert_eq!(pixels, &[[3., -2., 1., 0.]; 4]);
                blocks += 1;
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(blocks, 1);
    drop(publish(&scope, &value(3), region));
    assert!(retained(&scope, &root, region));
    assert!(!retained(&scope, &upstream, region));
    assert!(retained(&scope, &unrelated, region));
}

#[test]
fn only_submitted_gpu_work_promotes_the_selected_image() {
    let (device, queue) = crate::evaluation::test_device();
    let region = CellRegion::new([0, 0], [4, 1]);
    enum Delivery {
        Abandon,
        Submit,
        Sink,
    }
    for delivery in [Delivery::Abandon, Delivery::Submit, Delivery::Sink] {
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 192,
            },
        );
        let scope = context.materializations();
        scope.set_retention_enabled(true);
        let upstream = value(1);
        let unrelated = value(2);
        let root = Value::from_operation(domain(), [upstream.clone()], Forward);
        let image = Image {
            identity: root.output(region).unwrap().identity().unwrap().clone(),
            descriptor: Arc::new(ImageLayout {
                domain: domain(),
                region,
                format: ImageFormat::Rgba32Float,
                backing: ImageBacking::Buffer,
            }),
            image: ImageValue::new(buffer(&device, 3.)),
        };
        scope.publish(&image, true);
        drop(image);
        drop(publish(&scope, &upstream, region));
        drop(publish(&scope, &unrelated, region));
        let evaluation = context
            .request(
                root.clone(),
                Region {
                    bounds: region,
                    grid: domain().grid,
                },
                Tiling { tile: [4, 1] },
            )
            .unwrap();
        let submitted = !matches!(delivery, Delivery::Abandon);
        if matches!(delivery, Delivery::Sink) {
            let mut delivered = 0;
            let counts = context
                .evaluate(
                    &queue,
                    &evaluation,
                    || false,
                    |_, image, _| {
                        assert_eq!(image.region, region);
                        delivered += 1;
                        Ok(())
                    },
                )
                .unwrap()
                .unwrap();
            assert_eq!(delivered, 1);
            assert_eq!(counts.source_cells, 0);
        } else {
            let recorded = context.record(evaluation, scope.clone(), vec![]).unwrap();
            if submitted {
                let output = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 64,
                    usage: wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let mut encoder = device.create_command_encoder(&Default::default());
                recorded
                    .encode_result(&device, &mut encoder, &output)
                    .unwrap();
                context
                    .submit_with(&queue, encoder, || false, || recorded.submitted())
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    execute::read(&device, &queue, &output),
                    [[3., -0.25, 3., 9.]; 4]
                );
            }
        }
        drop(publish(&scope, &value(3), region));
        assert_eq!(retained(&scope, &root, region), submitted);
        assert_eq!(retained(&scope, &upstream, region), !submitted);
        assert!(retained(&scope, &unrelated, region));
        assert_eq!(scope.0.retention.bytes(), 192);
    }
}

#[test]
fn use_cannot_restore_disabled_retention_or_invalidate_an_independent_consumer() {
    let scope = store(64);
    let region = CellRegion::new([0, 0], [4, 1]);
    let upstream = value(1);
    let image = publish(&scope, &upstream, region);
    let weak = Arc::downgrade(&image.image);
    scope.set_retention_enabled(false);
    scope.used(&image.image);
    assert_eq!(scope.0.retention.bytes(), 0);
    assert!(!retained(&scope, &upstream, region));
    assert_eq!(image.as_host().unwrap(), &[[3., -2., 1., 0.]; 4]);
    drop(image);
    assert!(weak.upgrade().is_none());
    assert_eq!(scope.0.retention.bytes(), 0);
}
