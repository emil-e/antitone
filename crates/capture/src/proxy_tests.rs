use super::*;
use futures_lite::future::{block_on, poll_once};
use std::{sync::mpsc, time::Duration};

fn authored_scan() -> Arc<LoadedCapture> {
    LoadedCapture::open(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw/patches.dng"),
    )
    .unwrap()
}

#[test]
fn camera_consumers_share_live_pixels_but_the_capture_does_not_retain_them() {
    let source = authored_scan();
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut first = Box::pin(source.camera_proxy(move |source, stopped| {
        entered.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!stopped());
        fixture_proxy(source)
    }));
    assert!(block_on(poll_once(&mut first)).is_none());
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut joined = Box::pin(source.camera_proxy(|_, _| panic!("duplicate sampling")));
    assert!(block_on(poll_once(&mut joined)).is_none());
    drop(first);
    release.send(()).unwrap();
    let a = block_on(joined).unwrap();
    let b = block_on(source.camera_proxy(|_, _| panic!("live lease should be reused"))).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    let weak = Arc::downgrade(&a);
    drop((a, b));
    assert!(weak.upgrade().is_none());
    assert!(block_on(source.camera_proxy(|source, _| fixture_proxy(source))).is_ok());
}

#[test]
fn the_last_waiter_stops_sampling_and_a_new_request_can_begin_before_cleanup() {
    let source = authored_scan();
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    let mut first = Box::pin(source.camera_proxy(move |source, stopped| {
        entered.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
        finished.send((stopped(), source.area())).unwrap();
        Err(Error::Unavailable("retired sample"))
    }));
    assert!(block_on(poll_once(&mut first)).is_none());
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(first);
    let next = block_on(source.camera_proxy(|source, stopped| {
        assert!(!stopped());
        fixture_proxy(source)
    }))
    .unwrap();
    release.send(()).unwrap();
    assert_eq!(
        done.recv_timeout(Duration::from_secs(5)).unwrap(),
        (true, source.area())
    );
    assert_eq!(next.identity().unwrap(), &source.identity());
}

#[test]
fn packed_proxy_preserves_signed_shadows_fractional_light_white_and_highlights() {
    let samples = vec![[-0.25, 1., 2., 0.], [1. / 16777216., -0.125, 0., 0.]];
    let proxy = CaptureProxy::from_cached([2, 1], samples.clone(), DMat3::IDENTITY).unwrap();
    assert_eq!(size_of_val(proxy.encoded()), 12);
    assert_eq!(
        proxy.encoded(),
        &[[0xb400, 0x3c00, 0x4000], [0x0001, 0xb000, 0]]
    );
    assert_eq!(proxy.expand(), samples);
    let extremes = [[256., -256., 0., 0.]];
    assert_eq!(
        CaptureProxy::from_cached([1, 1], extremes.to_vec(), DMat3::IDENTITY)
            .unwrap()
            .expand(),
        extremes
    );
    for value in [f32::NAN, f32::INFINITY, 256.01, -256.01] {
        assert!(CaptureProxy::from_cached([1, 1], vec![[value; 4]], DMat3::IDENTITY).is_err());
    }
}

#[test]
fn the_proxy_grid_preserves_aspect_without_upscaling_or_including_the_origin_offset() {
    for (area, size) in [
        ([300, 400, 2024, 1012], [512, 256]),
        ([300, 400, 512, 640], [410, 512]),
        ([3, 5, 48, 46], [48, 46]),
        ([0, 0, 1, 6400], [1, 512]),
    ] {
        assert_eq!(CaptureProxy::dimensions_for(area.into()).unwrap(), size);
    }
}

#[test]
fn restored_proxy_identity_tracks_storage_without_retaining_samples() {
    let file = crate::FileKey::from_locator(Path::new("source.ARW"));
    let info = CaptureInfo::synthetic([0, 0, 1, 1], DMat3::IDENTITY.to_cols_array_2d());
    let restore =
        || CaptureProxy::from_verified_cache(file.clone(), &info, vec![[0x3c00; 3]]).unwrap();

    let first = restore();
    let identity = first.storage_identity();
    assert!(identity == first.clone().storage_identity());
    assert!(identity != restore().storage_identity());
    assert_eq!(identity.file(), Some(file.path()));
    drop(first);
    assert!(identity.pixels.upgrade().is_none());
}

#[test]
fn proxy_provenance_checks_the_file_frame_and_unity_basis() {
    let scan = authored_scan();
    let file = scan.file().clone();
    let other = FileKey::from_locator(&scan.path().with_file_name("another.dng"));
    let proxy = fixture_proxy(scan.clone()).unwrap();
    let restored =
        CaptureProxy::from_verified_cache(file.clone(), scan.info(), proxy.encoded().to_vec())
            .unwrap();
    for pixels in [&proxy, &restored] {
        assert!(pixels.matches_provenance(&file, scan.info()));
        assert!(!pixels.matches_provenance(&other, scan.info()));
        let mut different = scan.info().clone();
        different.area[0] += 1;
        assert!(!pixels.matches_provenance(&file, &different));
        different = scan.info().clone();
        different.transforms.unity.x_axis.x *= 2.;
        assert!(!pixels.matches_provenance(&file, &different));
    }
}

#[test]
fn native_sized_proxy_rounds_each_signed_sample_once() {
    let scan = authored_scan();
    let area = scan.area();
    let samples: Vec<_> = (0..area.width * area.height)
        .map(|i| {
            let v = i as f32 / (area.width * area.height) as f32;
            [v, -v, 1. + v, 0.]
        })
        .collect();
    assert!(CaptureProxy::from_samples(&scan, samples[1..].to_vec()).is_err());
    let proxy = CaptureProxy::from_samples(&scan, samples.clone()).unwrap();
    assert_eq!(proxy.dimensions(), [area.width, area.height]);
    assert_eq!(proxy.camera_to_ap1(), scan.info().transforms.unity);
    for (actual, expected) in proxy.expand().into_iter().zip(samples) {
        assert_eq!(
            actual,
            expected.map(|v| {
                let exponent = v.abs().max(2f32.powi(-14)).log2().floor() as i32;
                let step = 2f32.powi(exponent - 10);
                (v / step).round_ties_even() * step
            })
        );
    }
}
