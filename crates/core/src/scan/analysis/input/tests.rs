use super::*;

#[test]
fn capture_owns_one_original_rgb_raster_without_a_native_lease() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    let native = Arc::downgrade(&scan);
    let (input, photo_grid) = AnalysisInput::capture_with_photo_grid(&scan, || false)
        .unwrap()
        .unwrap();
    assert!(
        Arc::ptr_eq(&input, &photo_grid),
        "no upscaling for tiny RAWs"
    );
    let area = scan.area();
    assert_eq!(input.size(), [area.width, area.height]);
    assert_eq!(
        input.retained_bytes(),
        (size_of::<AnalysisInput>() + area.width as usize * area.height as usize * 12) as u64
    );
    let image = scan.camera_image().unwrap();
    for (index, &pixel) in input.rgb.iter().enumerate() {
        let x = area.x + index as u32 % area.width;
        let y = area.y + index as u32 / area.width;
        let expected = image.pixel_samples(x, y).unwrap();
        assert_eq!(pixel, [expected[0], expected[1], expected[2]]);
        assert_eq!(input.position(index).unwrap(), [x, y]);
        assert_eq!(
            input.source_light(index).unwrap(),
            image.pixel(x, y).unwrap()
        );
    }
    drop(scan);
    assert!(
        native.upgrade().is_none(),
        "camera evidence must not pin the original"
    );
    let selected = input
        .select(area, 16, |_| true, &mut || false)
        .unwrap()
        .unwrap();
    assert_eq!(selected.len(), 16);
    let expected: Vec<_> = (0..4)
        .flat_map(|y| {
            (0..4).map(move |x| {
                ((2 * y + 1) * area.height as usize / 8) * area.width as usize
                    + (2 * x + 1) * area.width as usize / 8
            })
        })
        .collect();
    assert_eq!(selected, expected);
}

#[test]
fn direct_grids_and_regional_selection_keep_original_source_positions() {
    let file = crate::dng_fixture::Fixture {
        side: 2048,
        ramp: true,
        ..Default::default()
    }
    .write();
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    let (input, photo_grid) = AnalysisInput::capture_with_photo_grid(&scan, || false)
        .unwrap()
        .unwrap();
    let active = scan.area();
    let extent = [active.width, active.height].map(u64::from);
    let maximum = extent[0].max(extent[1]);
    let image = scan.camera_image().unwrap();
    assert!(input.retained_bytes() <= (12 * 1024 * 1024 + size_of::<AnalysisInput>()) as u64);
    assert_ne!(photo_grid.position(0).unwrap(), input.position(0).unwrap());
    for (edge, grid, interior) in [(1024, &input, [391, 515]), (384, &photo_grid, [217, 191])] {
        let size = extent.map(|length| ((2 * length * edge + maximum) / (2 * maximum)) as u32);
        assert_eq!(grid.area(), active);
        assert_eq!(grid.size(), size);
        let [width, height] = size;
        for site in [[0, 0], [width - 1, 0], interior, [width - 1, height - 1]] {
            let index = (site[1] * width + site[0]) as usize;
            let [x, y] = std::array::from_fn(|axis| {
                [active.x, active.y][axis]
                    + ((2 * u64::from(site[axis]) + 1) * extent[axis] / (2 * u64::from(size[axis])))
                        as u32
            });
            assert_eq!(grid.position(index).unwrap(), [x, y]);
            let [r, g, b, _] = image.pixel_samples(x, y).unwrap();
            assert_eq!(grid.pixel(index).unwrap(), [r, g, b, 0.]);
        }
    }

    let area = Rect {
        x: scan.area().x + 37,
        y: scan.area().y + 51,
        width: 1501,
        height: 1037,
    };
    let whole = input
        .select(active, 128, |_| true, &mut || false)
        .unwrap()
        .unwrap();
    let expected: Vec<_> = whole
        .into_iter()
        .filter(|&i| {
            let [x, y] = input.position(i).unwrap();
            (area.x + 400..area.x + area.width).contains(&x)
                && (area.y..area.y + area.height).contains(&y)
        })
        .collect();
    let indices = input
        .select(area, 128, |p| p.x >= area.x + 400, &mut || false)
        .unwrap()
        .unwrap();
    assert!(!indices.is_empty() && indices.len() <= 128);
    assert_eq!(indices, expected);
}

#[test]
fn selection_does_not_read_excluded_pixels() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([2; 3]);
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    let mut input = AnalysisInput::capture(&scan, || false).unwrap().unwrap();
    input.rgb[0][0] = f32::NAN;
    let indices = input
        .select(
            input.area(),
            8192,
            |p| p.x != input.area().x || p.y != input.area().y,
            &mut || false,
        )
        .unwrap()
        .unwrap();
    assert!(!indices.contains(&0));
    assert!(AnalysisInput::capture(&scan, || true).unwrap().is_none());
    assert!(
        input
            .select(input.area(), 16, |_| true, &mut || true)
            .unwrap()
            .is_none()
    );
}
