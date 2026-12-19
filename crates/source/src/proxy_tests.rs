use super::*;

fn rounded_code(value: f32) -> f32 {
    // Ten fraction bits, with a subnormal step of 2⁻⁸ in camera units.
    let step = 2f32.powi((value.log2().floor() as i32).max(2) - 10);
    (value / step).round_ties_even() * step
}

#[test]
fn camera_consumers_share_live_pixels_but_the_development_does_not_retain_them() {
    let source = authored_scan();
    let (a, b) = std::thread::scope(|scope| {
        let worker = scope.spawn(|| source.camera_proxy().unwrap());
        let b = source.camera_proxy().unwrap();
        (worker.join().unwrap(), b)
    });
    assert!(Arc::ptr_eq(&a, &b));
    let weak = Arc::downgrade(&a);
    drop((a, b));
    assert!(weak.upgrade().is_none());
    assert!(source.camera_proxy().is_ok());
}

#[test]
fn packed_proxy_preserves_fractional_codes_white_and_highlights() {
    let proxy = CameraPixels::from_cached(
        [2, 1],
        vec![[0.25, 1., 65535., 0.], [65536., 131072., 0., 0.]],
        DMat3::IDENTITY,
    )
    .unwrap();
    assert_eq!(size_of_val(proxy.encoded()), 12);
    assert_eq!(proxy.encoded()[0], [0x0040, 0x0100, 0x3c00]);
    assert_eq!(
        proxy.expand(),
        [[0.25, 1., 65536., 0.], [65536., 131072., 0., 0.]]
    );
}

fn authored_scan() -> Arc<DevelopedSource> {
    DevelopedSource::open_fixture(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/raw/patches.dng"),
        None,
    )
    .unwrap()
}

#[test]
fn minified_camera_proxy_averages_a_bounded_grid_in_continuous_camera_units() {
    let scan = authored_scan();
    let proxy = CameraPixels::sample(&scan, 16).unwrap();
    let [width, height] = proxy.dimensions();
    let area = scan.area();
    let image = scan.camera_image().unwrap();
    assert!(area.width / width >= 2 && area.height / height >= 2);
    let decoded = proxy.expand();
    let mut distinguishes_point_sampling = false;
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0.; 3];
            // Quarter and three-quarter centres, independently of the raster helper.
            for sy in [1, 3] {
                for sx in [1, 3] {
                    let px = area.x + ((4 * x + sx) * area.width) / (4 * width);
                    let py = area.y + ((4 * y + sy) * area.height) / (4 * height);
                    let p = image.pixel_samples(px, py).unwrap();
                    for c in 0..3 {
                        sum[c] += f64::from(p[c]);
                    }
                }
            }
            let expected = sum.map(|value| rounded_code((value / 4.) as f32));
            let actual = decoded[(y * width + x) as usize];
            assert_eq!(actual[..3], expected, "sampled camera codes at [{x}, {y}]");
            let point = image
                .pixel_samples(
                    area.x + (2 * x + 1) * area.width / (2 * width),
                    area.y + (2 * y + 1) * area.height / (2 * height),
                )
                .unwrap();
            distinguishes_point_sampling |=
                (0..3).any(|c| (expected[c] - rounded_code(point[c])).abs() > 2.);
        }
    }
    assert!(
        distinguishes_point_sampling,
        "the fixture must expose a regression to a single sample, beyond code rounding"
    );
    assert_eq!(proxy.matrix, scan.camera_to_ap1());
}

#[test]
fn restored_proxy_identity_tracks_storage_without_retaining_samples() {
    let file = crate::FileKey::from_locator(Path::new("source.ARW"));
    let restore = || {
        CameraPixels::from_verified_cache(file.clone(), [1, 1], vec![[0x3c00; 3]], DMat3::IDENTITY)
            .unwrap()
    };

    let first = restore();
    let identity = first.storage_identity();
    assert!(identity == first.clone().storage_identity());
    assert!(identity != restore().storage_identity());
    assert_eq!(identity.file(), Some(file.path()));
    drop(first);
    assert!(identity.pixels.upgrade().is_none());
}

#[test]
fn known_proxy_provenance_checks_file_and_applied_gains() {
    let scan = authored_scan();
    let development =
        crate::Development::from_developed(&scan, crate::DevelopmentWhiteBalance::AsShot).unwrap();
    let file = crate::FileKey::from_locator(scan.path());
    let other = crate::FileKey::from_locator(&scan.path().with_file_name("another.dng"));
    let proxy = CameraPixels::from_source(&scan).unwrap();
    let restored = CameraPixels::from_verified_cache(
        file.clone(),
        proxy.dimensions(),
        proxy.encoded().to_vec(),
        proxy.camera_to_ap1(),
    )
    .unwrap();
    for pixels in [&proxy, &restored] {
        assert!(pixels.matches_provenance(&file, &development));
        assert!(!pixels.matches_provenance(&other, &development));
    }

    let mut different = development;
    different.white_balance[0] *= 2.;
    assert!(!proxy.matches_provenance(&file, &different));
}

#[test]
fn native_sized_camera_proxy_rounds_each_sample_once_without_upscaling() {
    let scan = authored_scan();
    let proxy = CameraPixels::from_source(&scan).unwrap();
    assert_eq!(proxy.dimensions(), [scan.area().width, scan.area().height]);
    let image = scan.camera_image().unwrap();
    let decoded = proxy.expand();
    for y in 0..proxy.height {
        for x in 0..proxy.width {
            let expected = image
                .pixel_samples(scan.area().x + x, scan.area().y + y)
                .unwrap();
            let actual = decoded[(y * proxy.width + x) as usize];
            assert_eq!(actual, expected.map(rounded_code));
        }
    }
}
