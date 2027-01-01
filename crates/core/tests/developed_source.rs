#![cfg(all(feature = "raw", feature = "gpu"))]

use antitone::{
    capture::{CaptureInfo, LoadedCapture},
    evaluation::Context,
    flat_field::FlatField,
    gpu::{submission::Queue, test_device},
    photographic::camera,
    raw::{Rect, capture},
    sampling::camera::reference,
    scan::CameraReference,
    source_measurements::SourceGrid,
};
use glam::DVec3;
use std::sync::{Arc, Barrier};

#[path = "../../../tests/support/raw_fixture.rs"]
mod fixture;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;

fn region() -> Rect {
    Rect::from([8, 8, 16, 16])
}

fn light(source: &LoadedCapture, context: &Context, queue: &Queue) -> Vec<[f32; 4]> {
    let area = source.area();
    camera::read(
        context,
        queue,
        camera::camera_source(source).unwrap(),
        area,
        [area.width, area.height],
        || false,
    )
    .unwrap()
}

#[test]
fn the_decoded_capture_matches_inspection_and_yields_unbalanced_camera_light() {
    let file = fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
    let header = capture::inspect(file.path()).unwrap();
    let source = LoadedCapture::open(file.path()).unwrap();
    assert_eq!(header.geometry.raster, [fixture::SIDE; 2]);
    assert_eq!(source.raw().header().geometry, header.geometry);
    assert_eq!(source.info(), &CaptureInfo::from(&header));
    assert_eq!(source.area(), header.developed_area());
    assert_eq!(
        source.camera_model(),
        format!("{} {}", header.make, header.model).trim()
    );
    assert_ne!(
        source.info().transforms.as_shot.unwrap(),
        source.info().transforms.unity
    );

    let (device, queue) = test_device();
    let context = Context::new(&device, Default::default());
    let samples = light(&source, &context, &queue);
    assert_eq!(samples.len(), fixture::SIDE.pow(2) as usize);
    let expected = DVec3::new(8000., 16000., 24000.) / 65535.;
    let sites = SourceGrid::capture(&source, &context, &queue, || false)
        .unwrap()
        .unwrap();
    assert_eq!(sites.size(), [fixture::SIDE; 2]);
    for (i, [r, g, b, _]) in samples.into_iter().enumerate() {
        let pixel = DVec3::new(r.into(), g.into(), b.into());
        assert!((pixel - expected).abs().max_element() < 2e-6, "{pixel:?}");
        assert_eq!(sites.source_light(i).unwrap(), pixel);
    }
}

#[test]
fn leases_keep_captures_alive_with_independent_correction_contexts() {
    let file = fixture::bayer_dng();
    let source = LoadedCapture::open(file.path()).unwrap();
    let weak = Arc::downgrade(&source);
    let corrected_lease = source.clone();
    let (device, queue) = test_device();
    let context = Context::new(&device, Default::default());
    let image = CameraReference::new(&source, &context, &queue).unwrap();
    let point = [16, 16];
    let original = image.sample(point).unwrap();
    let field =
        FlatField::from_nodes(source.info().area, [2, 2], vec![DVec3::splat(2.); 4]).unwrap();
    let baseline_proxy = camera::proxy(&context, &queue, &source).unwrap();
    assert_eq!(image.corrected(Some(&field), point).unwrap(), original * 2.);
    assert_eq!(image.sample(point).unwrap(), original);
    let mean = reference(&source, None, region(), &context, &queue).unwrap();
    let corrected_mean =
        reference(&corrected_lease, Some(&field), region(), &context, &queue).unwrap();
    assert!((corrected_mean - mean * 2.).abs().max_element() < 1e-12);
    let area = source.area();
    let outside = FlatField::from_nodes(
        [area.right(), area.bottom(), 1, 1],
        [2, 2],
        vec![DVec3::splat(4.); 4],
    )
    .unwrap();
    assert_eq!(
        image.corrected(Some(&outside), point).unwrap(),
        original * 4.
    );
    assert_eq!(
        camera::proxy(&context, &queue, &source).unwrap().expand(),
        baseline_proxy.expand()
    );
    drop(source);
    assert!(weak.upgrade().is_some());
    let leased = CameraReference::new(&corrected_lease, &context, &queue).unwrap();
    drop(corrected_lease);
    assert!(weak.upgrade().is_none());
    // Evaluation owns the decoded data it needs, not the source wrapper.
    assert_eq!(
        leased.corrected(Some(&field), point).unwrap(),
        original * 2.
    );
}

#[test]
fn synchronized_handoff_concurrent_readers_and_receiver_final_release() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<LoadedCapture>();
    let file = fixture::bayer_dng();
    let source = LoadedCapture::open(file.path()).unwrap();
    let (device, queue) = test_device();
    let context = Context::new(&device, Default::default());
    let read = |source: &LoadedCapture| {
        for _ in 0..8 {
            let actual = reference(source, None, region(), &context, &queue).unwrap();
            let expected = DVec3::new(8000., 16000., 24000.) / 65535.;
            assert!((actual - expected).abs().max_element() < 2e-6);
        }
        light(source, &context, &queue)
    };
    let expected = light(&source, &context, &queue);
    let weak = Arc::downgrade(&source);
    let barrier = Barrier::new(3);
    let (send, receive) = std::sync::mpsc::channel::<Arc<LoadedCapture>>();
    let (finished, wait) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let reader = source.clone();
        let start = &barrier;
        let a = scope.spawn(move || {
            start.wait();
            let actual = read(&reader);
            drop(reader);
            finished.send(()).unwrap();
            actual
        });
        let b = scope.spawn(move || {
            let source = receive.recv().unwrap();
            start.wait();
            let actual = read(&source);
            wait.recv().unwrap();
            drop(source);
            actual
        });
        send.send(source).unwrap();
        drop(send);
        barrier.wait();
        assert_eq!(a.join().unwrap(), expected);
        assert_eq!(b.join().unwrap(), expected);
    });
    assert!(weak.upgrade().is_none());
}
