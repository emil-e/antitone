use super::super::RequestPolicy;
use super::*;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn live_requests_can_gain_optional_ownership_from_an_independent_consumer() {
    let (device, _) = crate::evaluation::test_device();
    for pending in [false, true] {
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 128,
            },
        );
        let scope = context.materializations();
        scope.set_retention_enabled(true);
        let value = ImageValue::new(buffer(&device, 7.));
        let (send, receive) = futures_channel::oneshot::channel();
        let mut send = Some(send);
        let key = RetainedKey::new(("live then optional", pending));
        let mut live = Box::pin(scope.obtain_for(
            key.clone(),
            Arc::new(64u64),
            64,
            RequestPolicy { retain: false },
            move || async move { receive.await.map_err(|_| Error::Cancelled) },
        ));
        let mut task = std::task::Context::from_waker(futures_util::task::noop_waker_ref());
        assert!(live.as_mut().poll(&mut task).is_pending());
        let held = if pending {
            None
        } else {
            send.take().unwrap().send(value.clone()).unwrap();
            Some(pollster::block_on(live.as_mut()).unwrap())
        };
        assert_eq!(
            context.retained_bytes(),
            0,
            "the first consumer did not select optional ownership"
        );
        let optional = scope.obtain(key.clone(), Arc::new(64u64), 64, || async {
            panic!("a joined request must not recompute")
        });
        if pending {
            send.take().unwrap().send(value.clone()).unwrap();
        }
        let joined = pollster::block_on(optional).unwrap();
        let first = held.unwrap_or_else(|| pollster::block_on(live.as_mut()).unwrap());
        assert!(Arc::ptr_eq(&first.image, &joined.image));
        assert_eq!(context.retained_bytes(), 64);
        drop((first, joined, live, value));
        assert!(
            scope.find_ready::<u64>(&key, |_| true).is_some(),
            "the independent optional consumer keeps its ownership after live consumers retire"
        );
    }
}

#[test]
fn live_consumers_do_not_remove_an_independently_retained_value() {
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let scope = context.materializations();
    scope.set_retention_enabled(true);
    let value = ImageValue::new(buffer(&device, 4.));
    let key = RetainedKey::new("optional then live");
    let first = pollster::block_on(scope.obtain(
        key.clone(),
        Arc::new(64u64),
        64,
        move || async move { Ok(value) },
    ))
    .unwrap();
    let joined = pollster::block_on(scope.obtain_for(
        key.clone(),
        Arc::new(64u64),
        64,
        RequestPolicy { retain: false },
        || async { panic!("live join must consume the existing value") },
    ))
    .unwrap();
    assert!(Arc::ptr_eq(&first.image, &joined.image));
    drop((first, joined));
    assert_eq!(context.retained_bytes(), 64);
    assert!(scope.find_ready::<u64>(&key, |_| true).is_some());
}

#[test]
fn evicting_optional_images_keeps_chosen_limit_and_live_consumers() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 64,
        },
    );
    let scope = context.test_materializations(true);
    let image = produce(&scope, 91, buffer(&device, 2.));
    assert_eq!(context.retained_bytes(), 64);
    scope.evict_optional();
    assert_eq!(context.retained_bytes(), 0);
    assert_eq!(context.cache_policy().generated_bytes, 64);
    assert_eq!(
        execute::read(&device, &queue, image.as_buffer().unwrap()),
        [[2., -0.25, 3., 9.]; 4]
    );
    assert!(
        !scope.ready::<u32>(&image.identity).is_empty(),
        "eviction does not revoke a live consumer"
    );
}

struct Constant(Arc<AtomicUsize>);
impl Source for Constant {
    fn domain(&self) -> Domain {
        let region = [0, 0, 2, 2].into();
        Domain {
            bounds: Some(region),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("live source execution"))
    }
    fn read(&self, r: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(vec![
            [2., -0.25, 3., 9.];
            r.width as usize * r.height as usize
        ])
    }
}
#[test]
fn single_and_batched_materializations_preserve_independent_retention_choices() {
    let (device, queue) = crate::evaluation::test_device();
    for (batch, optional) in [(false, false), (false, true), (true, false), (true, true)] {
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 128,
            },
        );
        let scope = context.materializations();
        scope.set_retention_enabled(true);
        let reads = Arc::new(AtomicUsize::new(0));
        let root = source(Arc::new(Constant(reads.clone())));
        let key = root.identity().unwrap().clone();
        let request = context
            .request(
                root.clone(),
                Region {
                    bounds: root.domain().finite().unwrap(),
                    grid: root.domain().grid,
                },
                Tiling { tile: [2, 2] },
            )
            .unwrap();
        let live = request.clone().without_retention();
        let images = if batch {
            pollster::block_on(futures_util::future::try_join_all(
                context
                    .materialize_many(
                        &queue,
                        &scope,
                        vec![
                            live.clone(),
                            if optional {
                                request.clone()
                            } else {
                                live.clone()
                            },
                        ],
                    )
                    .unwrap(),
            ))
            .unwrap()
        } else {
            vec![
                pollster::block_on(
                    context
                        .materialize(
                            &queue,
                            &scope,
                            live,
                            ImageFormat::Rgba32Float,
                            ImageBacking::Buffer,
                        )
                        .unwrap(),
                )
                .unwrap(),
            ]
        };
        let mut images = images;
        if optional && !batch {
            images.push(
                pollster::block_on(
                    context
                        .materialize(
                            &queue,
                            &scope,
                            request,
                            ImageFormat::Rgba32Float,
                            ImageBacking::Buffer,
                        )
                        .unwrap(),
                )
                .unwrap(),
            );
        }
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert_eq!(context.retained_bytes(), if optional { 64 } else { 0 });
        if images.len() > 1 {
            assert!(Arc::ptr_eq(&images[0].image, &images[1].image));
        }
        let joined = scope.find_ready::<ImageLayout>(&key, |_| true).unwrap();
        drop(images);
        assert_eq!(
            execute::read(&device, &queue, joined.as_buffer().unwrap()),
            [[2., -0.25, 3., 9.]; 4]
        );
        drop(joined);
        assert_eq!(
            scope.find_ready::<ImageLayout>(&key, |_| true).is_some(),
            optional,
            "only an independently selected optional request keeps discovery after consumers retire"
        );
    }
}
#[test]
fn inline_execution_inherits_a_live_roots_reservation() {
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let scope = context.materializations();
    scope.set_retention_enabled(true);
    let region = [0, 0, 2, 2].into();
    let layout = Arc::new(ImageLayout {
        domain: Domain {
            bounds: Some(region),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        },
        region,
        format: ImageFormat::Rgba32Float,
        backing: ImageBacking::Buffer,
    });
    let key = RetainedKey::new("queued live root");
    let queued = scope.obtain_for(
        key.clone(),
        layout.clone(),
        64,
        RequestPolicy { retain: false },
        || async {
            panic!("inline production must fulfil the calculation before queued work starts")
        },
    );
    let (future, producer) = scope.claim_unit(key.clone(), layout);
    producer
        .unwrap()
        .complete(Ok(ImageValue::new(buffer(&device, 5.))));
    let completed = pollster::block_on(future).unwrap();
    assert_eq!(
        context.retained_bytes(),
        0,
        "stealing a queued root must not promote it to optional retention"
    );
    drop((queued, completed));
    assert!(scope.find_ready::<ImageLayout>(&key, |_| true).is_none());
}
