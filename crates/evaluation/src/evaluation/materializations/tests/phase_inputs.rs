use super::*;

fn image(device: &wgpu::Device, key: u32, value: f32) -> Image<ImageLayout> {
    let region: CellRegion = [0, 0, 2, 2].into();
    Image {
        identity: RetainedKey::new(key),
        descriptor: Arc::new(ImageLayout {
            domain: Domain {
                bounds: Some(region),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            region,
            format: ImageFormat::Rgba32Float,
            backing: ImageBacking::Buffer,
        }),
        image: ImageValue::new(buffer(device, value)),
    }
}

#[test]
fn zero_retention_preserves_published_inputs_until_their_last_live_owner_retires() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let store = context.materializations();
    let input = image(&device, 1, 2.);
    store.submitted_image(&input);
    store.submitted_image(&input);
    assert_eq!(context.retained_bytes(), 0);
    let joined = store
        .find_ready::<ImageLayout>(&input.identity, |_| true)
        .unwrap();
    assert!(Arc::ptr_eq(&joined.image, &input.image));
    let key = input.identity.clone();
    drop(input);
    assert_eq!(
        execute::read(&device, &queue, joined.as_buffer().unwrap()),
        [[2., -0.25, 3., 9.]; 4],
        "another live consumer keeps the real pixels usable"
    );
    drop(joined);
    assert!(store.find_ready::<ImageLayout>(&key, |_| true).is_none());
}

#[test]
fn published_inputs_compete_with_other_results_under_the_same_retention_budget() {
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let store = context.materializations();
    let selected = image(&device, 1000, 7.);
    let key = selected.identity.clone();
    store.submitted_image(&selected);
    drop(selected);
    let mut last = None;
    for index in 0..64 {
        let input = image(&device, index, index as f32);
        store.submitted_image(&input);
        last = Some(input.identity.clone());
        drop(input);
        assert!(context.retained_bytes() <= 128);
    }
    assert_eq!(context.retained_bytes(), 128);
    assert!(store.find_ready::<ImageLayout>(&key, |_| true).is_none());
    assert!(
        store
            .find_ready::<ImageLayout>(&last.unwrap(), |_| true)
            .is_some(),
        "a submitted input remains reusable after its producer retires"
    );
}

#[test]
fn costly_results_survive_streaming_but_age_unless_used() {
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 192,
        },
    );
    let store = context.materializations();
    let publish = |key, work| {
        let input = image(&device, key, key as f32);
        let mut cost = Cost::default();
        cost.add(work);
        cost.materialize(&input.image);
        store.submitted_image(&input);
    };
    let present = |key: u32| {
        !store
            .ready::<ImageLayout>(&RetainedKey::new(key))
            .is_empty()
    };

    publish(1, 3);
    publish(2, 3);
    for key in 3..=5 {
        publish(key, 1);
    }
    assert!(present(1) && present(2));
    assert!(!present(3) && !present(4));
    assert_eq!(context.retained_bytes(), 192);

    let selected = store.ready::<ImageLayout>(&RetainedKey::new(1u32));
    store.used(&selected[0].image);
    drop(selected);
    publish(6, 1);
    assert!(present(1) && present(5) && present(6));
    assert!(!present(2), "unused expensive work eventually ages out");

    let full = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 192,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    drop(produce(&store, 7, full));
    assert!(!present(1) && !present(5) && !present(6));
    assert_eq!(context.retained_bytes(), 192, "no capacity is reserved");
    context.set_retention_limit(0);
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn evicted_live_images_can_return_only_into_spare_capacity() {
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let store = context.materializations();
    let live = image(&device, 1, 1.);
    store.submitted_image(&live);
    store.submitted_image(&image(&device, 2, 2.));
    store.submitted_image(&image(&device, 3, 3.));

    store.submitted_values([&live.image]);
    store.submitted_image(&live);
    assert_eq!(context.retained_bytes(), 128);
    for key in [2u32, 3] {
        assert!(
            !store
                .ready::<ImageLayout>(&RetainedKey::new(key))
                .is_empty()
        );
    }
    store.release_optional(&RetainedKey::new(2u32));
    assert_eq!(context.retained_bytes(), 64);
    store.submitted_values([&live.image]);
    drop(live);
    assert_eq!(context.retained_bytes(), 128);
    assert!(
        !store
            .ready::<ImageLayout>(&RetainedKey::new(1u32))
            .is_empty()
    );
}

#[test]
fn failed_admission_cannot_keep_evicting_around_a_recording_reservation() {
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let store = context.materializations();
    let mut layout = generated_layout();
    layout.region.width = 5;
    layout.domain.bounds = Some(layout.region);
    let reservation = store
        .generated_image(&device, &RetainedKey::new(10u32), layout, true, true)
        .unwrap()
        .unwrap();
    let small = |key| {
        let pixels = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 48,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        drop(produce(&store, key, pixels));
    };
    small(1);
    let live = image(&device, 2, 2.);
    store.submitted_image(&live);
    assert!(!store.ready::<u32>(&RetainedKey::new(1u32)).is_empty());
    small(3);
    store.submitted_values([&live.image]);
    assert!(!store.ready::<u32>(&RetainedKey::new(3u32)).is_empty());
    drop(reservation);
    store.submitted_values([&live.image]);
    assert_eq!(context.retained_bytes(), 112);
}

#[test]
fn repeated_publication_retains_one_physical_result_once() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let store = context.materializations();
    let selected = image(&device, 1, 4.);
    let key = selected.identity.clone();
    store.submitted_image(&selected);
    store.submitted_image(&selected);
    drop(selected);
    let retained = store.find_ready::<ImageLayout>(&key, |_| true).unwrap();
    assert_eq!(context.retained_bytes(), 64);
    assert_eq!(
        execute::read(&device, &queue, retained.as_buffer().unwrap()),
        [[4., -0.25, 3., 9.]; 4]
    );
}

#[test]
fn submitted_use_can_restore_optional_ownership_after_pressure_but_discovery_cannot() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let store = context.materializations();
    let input = image(&device, 1, 3.);
    store.submitted_image(&input);
    assert_eq!(context.retained_bytes(), 64);
    store.set_retention_enabled(false);
    assert_eq!(context.retained_bytes(), 0);
    store.set_retention_enabled(true);
    drop(
        store
            .find_ready::<ImageLayout>(&input.identity, |_| true)
            .unwrap(),
    );
    assert_eq!(context.retained_bytes(), 0);
    let target = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 64,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(input.as_buffer().unwrap(), 0, &target, 0, 64);
    queue.submit([encoder.finish()]);
    store.submitted_values([&input.image]);
    assert_eq!(context.retained_bytes(), 64);
    assert_eq!(
        execute::read(&device, &queue, &target),
        [[3., -0.25, 3., 9.]; 4]
    );
    let key = input.identity.clone();
    drop(input);
    assert!(store.find_ready::<ImageLayout>(&key, |_| true).is_some());
    store.set_retention_enabled(false);
    assert!(store.find_ready::<ImageLayout>(&key, |_| true).is_none());
}

#[test]
fn phase_publication_preserves_an_independent_pending_requests_optional_ownership() {
    use std::future::Future;
    let (device, _) = crate::evaluation::test_device();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 128,
        },
    );
    let store = context.materializations();
    let input = image(&device, 1, 5.);
    let (send, receive) = futures_channel::oneshot::channel::<Arc<ImageValue>>();
    let mut pending = Box::pin(store.obtain(
        input.identity.clone(),
        input.descriptor.clone(),
        64,
        move || async move { receive.await.map_err(|_| Error::Cancelled) },
    ));
    let mut task = std::task::Context::from_waker(futures_util::task::noop_waker_ref());
    assert!(
        pending.as_mut().poll(&mut task).is_pending(),
        "the independent request must actually be pending when the phase publishes"
    );
    store.submitted_image(&input);
    let published = store
        .find_ready::<ImageLayout>(&input.identity, |_| true)
        .unwrap();
    assert_eq!(context.retained_bytes(), 64);
    send.send(input.image.clone()).unwrap();
    let completed = pollster::block_on(pending).unwrap();
    assert!(Arc::ptr_eq(&completed.image, &published.image));
}
