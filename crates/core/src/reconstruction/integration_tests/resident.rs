use super::streaming::{fixture, output};
use super::{materialize, read_buffer, request, test_context};
use crate::evaluation::{CellRegion as Rect, *};
use crate::gpu::submission::Queue;
use crate::reconstruction::{Mapping, reconstruct_mapped};
use futures_util::FutureExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn materialize_source(
    context: &Context,
    queue: &Queue,
    value: &Value,
    size: [u32; 2],
    backing: ImageBacking,
) -> Image<ImageLayout> {
    materialize(
        context,
        queue,
        request(context, value.clone(), size),
        backing,
    )
}

fn published(context: &Context, value: &Value) -> Option<Image<ImageLayout>> {
    let region = value.domain().finite().unwrap();
    let output = value.output(region).unwrap();
    context
        .materializations()
        .find_ready(output.identity().unwrap(), |layout: &ImageLayout| {
            layout.region == region && layout.backing == ImageBacking::Buffer
        })
}

#[test]
fn a_large_resident_aperture_uses_bounded_contributions_without_reacquiring_source_pixels() {
    let size = [512, 256];
    let (input, reads) = fixture(
        size,
        (0..512 * 256)
            .map(|i| [if i % 2 == 0 { -1. } else { 3. }, -2., 4., 1.])
            .collect(),
    );
    let (context, queue) = test_context();
    let resident = materialize_source(&context, &queue, &input, size, ImageBacking::Texture);
    assert!(!reads.lock().unwrap().is_empty());
    reads.lock().unwrap().clear();

    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let observation = queue.observe_submissions(move || {
        observed.fetch_add(1, Ordering::SeqCst);
    });
    let map = Mapping {
        start: [0.; 2],
        axes: [[512., 0.], [0., 256.]],
    };
    let root = reconstruct_mapped(input, output(map, [0, 0, 1, 1].into()), map).unwrap();
    let evaluation = request(&context, root, size);
    let image = materialize(&context, &queue, evaluation, ImageBacking::Buffer);
    assert!(reads.lock().unwrap().is_empty());
    assert!(
        count.load(Ordering::SeqCst) > 0,
        "the reduction submitted GPU work"
    );
    drop(observation);

    let lease = Arc::downgrade(&resident.image);
    drop(resident);
    assert!(
        lease.upgrade().is_none(),
        "a finished reduction need not own its source"
    );
    assert_eq!(context.retained_bytes(), 0);
    let actual = read_buffer(context.device(), &queue, image.as_buffer().unwrap());
    for (a, b) in actual[0][..3].iter().zip([1., -2., 4.]) {
        assert!((*a - b).abs() < 2e-5, "{actual:?}");
    }
    assert_eq!(actual[0][3], 9.);
}

#[test]
fn a_long_resident_reduction_still_needs_a_worker_with_warm_programs() {
    let size = [512, 2560];
    let (input, reads) = fixture(size, vec![[-2., 3., 10_000., 8.]; 512 * 2560]);
    let (context, queue) = test_context();
    let resident = materialize_source(&context, &queue, &input, size, ImageBacking::Buffer);
    assert!(!reads.lock().unwrap().is_empty());
    reads.lock().unwrap().clear();

    let mapping = Mapping {
        start: [0.; 2],
        axes: [[512., 0.], [0., 2560.]],
    };
    let region = Rect::new([0, 0], [1, 1]);
    let root = reconstruct_mapped(input, output(mapping, region), mapping).unwrap();
    let evaluation = request(&context, root.clone(), [1, 1]);
    let mut work = Box::pin(context.request_images(&queue, vec![evaluation.clone()]));
    assert!(work.as_mut().now_or_never().is_none());
    assert!(reads.lock().unwrap().is_empty());
    assert!(published(&context, &root).is_none());
    let images = pollster::block_on(work).unwrap();
    assert_eq!(images.len(), 1);
    let image = published(&context, &root).expect("completed worker image");
    assert_eq!(image.as_buffer().unwrap(), images[0].buffer());
    assert_eq!(
        read_buffer(context.device(), &queue, images[0].buffer()),
        vec![[-2., 3., 10_000., 8.]]
    );

    drop((images, image));
    assert!(published(&context, &root).is_none());
    assert!(
        context
            .request_images(&queue, vec![evaluation])
            .now_or_never()
            .is_none(),
        "even with compiled programs the long reduction must stay phased"
    );
    assert!(
        reads.lock().unwrap().is_empty(),
        "phased execution still reuses the resident source"
    );
    drop(resident);
}

#[test]
fn related_small_reconstructions_submit_on_the_first_poll_with_warm_programs() {
    let size = [128, 64];
    let (input, reads) = fixture(
        size,
        (0..128 * 64)
            .map(|i| [(i % 128) as f32, (i / 128) as f32 - 10., -4., 1.])
            .collect(),
    );
    let (context, queue) = test_context();
    let resident = materialize_source(&context, &queue, &input, size, ImageBacking::Buffer);
    assert!(!reads.lock().unwrap().is_empty());
    reads.lock().unwrap().clear();

    let mapping = Mapping {
        start: [0.; 2],
        axes: [[2., 0.], [0., 2.]],
    };
    let roots = [[2, 2], [3, 1]].map(|size| {
        let region = Rect::new([0, 0], size);
        reconstruct_mapped(input.clone(), output(mapping, region), mapping).unwrap()
    });
    let evaluations: Vec<_> = roots
        .iter()
        .map(|root| request(&context, root.clone(), size))
        .collect();

    // Warm the programs, not the output cache.
    let warmup = pollster::block_on(context.request_images(&queue, evaluations.clone())).unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    drop(warmup);
    assert!(roots.iter().all(|root| published(&context, root).is_none()));

    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let observation = queue.observe_submissions(move || {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    let images = context
        .request_images(&queue, evaluations)
        .now_or_never()
        .expect("both short reductions can run directly from resident inputs")
        .unwrap();
    assert_eq!(images.len(), roots.len());
    assert!(
        (1..=roots.len()).contains(&count.load(Ordering::Relaxed)),
        "resident inputs need no separate transfer or accumulation submissions"
    );
    drop(observation);
    assert!(reads.lock().unwrap().is_empty());

    let source_lease = Arc::downgrade(&resident.image);
    drop(resident);
    for ((root, image), width) in roots.iter().zip(&images).zip([2, 3]) {
        let ready = published(&context, root).expect("submitted reconstruction");
        assert_eq!(ready.as_buffer().unwrap(), image.buffer());
        for (i, pixel) in read_buffer(context.device(), &queue, image.buffer())
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                pixel,
                [
                    2. * (i % width) as f32 + 0.5,
                    2. * (i / width) as f32 - 9.5,
                    -4.,
                    9.
                ]
            );
        }
    }
    assert!(
        source_lease.upgrade().is_none(),
        "live outputs do not retain the source"
    );
    assert_eq!(context.retained_bytes(), 0);
}
