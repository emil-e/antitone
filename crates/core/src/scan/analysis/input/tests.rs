use super::*;

#[test]
fn capture_owns_one_original_rgb_raster_without_a_native_lease() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let scan = DevelopedSource::open_fixture(file.path(), None).unwrap();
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
    let scan = DevelopedSource::open_fixture(file.path(), None).unwrap();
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
fn eligible_ranks_cover_thin_strips_without_locking_to_periodic_columns() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([2; 3]);
    let scan = DevelopedSource::open_fixture(file.path(), None).unwrap();
    let input = AnalysisInput::capture(&scan, || false).unwrap().unwrap();
    let area = input.area();
    assert_eq!(input.size(), [64, 64]);
    let strip = Rect::from([area.x + 5, area.y + 2, 8, 60]);
    let select = |budget| {
        input
            .select_eligible(
                strip,
                budget,
                |p| !(p.y - area.y).is_multiple_of(3),
                &mut || false,
            )
            .unwrap()
            .unwrap()
    };
    let expected: Vec<_> = (2..62)
        .filter(|y| y % 3 != 0)
        .flat_map(|y| (5..13).map(move |x| y * 64 + x))
        .collect();
    assert_eq!(select(512), expected);

    let one_per_row = select(40);
    assert_eq!(one_per_row.len(), 40);
    assert_eq!(one_per_row, select(40));
    let mut columns = [false; 8];
    for (&index, row) in one_per_row.iter().zip(expected.as_chunks::<8>().0) {
        assert!(row.contains(&index));
        columns[index % 64 - 5] = true;
    }
    assert!(columns.into_iter().all(|sampled| sampled));

    let sparse = select(137);
    assert_eq!(sparse.len(), 137);
    assert!(sparse.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(sparse.iter().all(|index| expected.contains(index)));
    assert!(
        input
            .select_eligible(area, 16, |_| false, &mut || false)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    let mut rows = 0;
    assert!(
        input
            .select_eligible(area, 16, |_| true, &mut || {
                rows += 1;
                rows == 3
            })
            .unwrap()
            .is_none()
    );
}

#[test]
fn selection_does_not_read_excluded_pixels() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([2; 3]);
    let scan = DevelopedSource::open_fixture(file.path(), None).unwrap();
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
