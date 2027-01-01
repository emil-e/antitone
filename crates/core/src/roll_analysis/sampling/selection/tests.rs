use super::*;

#[test]
fn small_frames_keep_all_photo_sites_and_stratify_picture_samples() {
    let area = Rect::from([0, 0, 64, 64]);
    let input = SourceGrid::fixture(area, |_| [0.; 3]);
    let (size, sites) = photo_sites(&input);
    assert_eq!(size, input.size(), "no upscaling for tiny RAWs");
    assert!(sites.eq(0..64 * 64));
    let selected = picture_sites(&input, area, 16, |_| true, &mut || false)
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
fn photo_subset_preserves_the_original_offset_and_tie_breaks() {
    let input = SourceGrid::fixture([41, 77, 6144, 192].into(), |_| [0.; 3]);
    // Three photo cells span eight retained sites. The middle cell lands on a tie.
    let (size, sites) = photo_sites(&input);
    assert_eq!(size, [384, 12]);
    let sites: Vec<_> = sites.collect();
    assert_eq!(sites.len(), 384 * 12);
    assert_eq!(&sites[..3], &[1024 + 1, 1024 + 4, 1024 + 6]);
    assert_eq!(input.position(sites[0]).unwrap(), [50, 86]);
    assert_eq!(input.position(sites[384]).unwrap(), [50, 104]);
    assert_eq!(input.position(*sites.last().unwrap()).unwrap(), [6176, 260]);
}

#[test]
fn picture_eligibility_filters_a_fixed_pattern_in_native_coordinates() {
    let active = Rect::from([3, 5, 2032, 2030]);
    let input = SourceGrid::fixture(active, |_| [0.; 3]);
    let area = Rect {
        x: active.x + 37,
        y: active.y + 51,
        width: 1501,
        height: 1037,
    };
    let whole = picture_sites(&input, active, 128, |_| true, &mut || false)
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
    let indices = picture_sites(&input, area, 128, |p| p.x >= area.x + 400, &mut || false)
        .unwrap()
        .unwrap();
    assert!(!indices.is_empty() && indices.len() <= 128);
    assert_eq!(indices, expected);
}

#[test]
fn eligible_ranks_cover_thin_strips_without_locking_to_periodic_columns() {
    let area = Rect::from([0, 0, 64, 64]);
    let input = SourceGrid::fixture(area, |_| [0.; 3]);
    assert_eq!(input.size(), [64, 64]);
    let strip = Rect::from([area.x + 5, area.y + 2, 8, 60]);
    let select = |budget| {
        rebate_sites(
            &input,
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
        rebate_sites(&input, area, 16, |_| false, &mut || false)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    let mut rows = 0;
    assert!(
        rebate_sites(&input, area, 16, |_| true, &mut || {
            rows += 1;
            rows == 3
        })
        .unwrap()
        .is_none()
    );
}

#[test]
fn selection_does_not_read_excluded_pixels() {
    let input = SourceGrid::fixture([0, 0, 64, 64].into(), |i| {
        if i == 0 { [f32::NAN; 3] } else { [0.; 3] }
    });
    let indices = picture_sites(
        &input,
        input.area(),
        8192,
        |p| p.x != input.area().x || p.y != input.area().y,
        &mut || false,
    )
    .unwrap()
    .unwrap();
    assert!(!indices.contains(&0));
    assert!(
        picture_sites(&input, input.area(), 16, |_| true, &mut || true)
            .unwrap()
            .is_none()
    );
}
