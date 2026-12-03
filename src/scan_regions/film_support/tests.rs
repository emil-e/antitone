use super::*;

#[test]
fn safety_band_excludes_perforations_and_cuts_without_inventing_a_camera_edge() {
    // One preview cell spans ten source pixels. The hole is a single interior
    // cell; the straight cut is represented by cells, not a fitted line.
    let size = [32, 24];
    let cells = (0..size[1]).flat_map(|y| {
        (0..size[0]).map(move |x| match (x, y) {
            (28.., _) | (6, 8) => Cell::Excluded,
            (12..24, 5..20) => Cell::Attenuated,
            _ => Cell::Clear,
        })
    });
    let mask = FilmSupport::new(size, cells);
    mask.validate().unwrap();
    let active = [10, 12, 320, 240].into();
    let classify = |x, y, inset| mask.classify([x, y, 4, 4].into(), active, inset);
    assert_eq!(classify(10, 12, 4.), Cell::Clear); // camera corner
    assert_eq!(classify(68, 93, 0.), Cell::Excluded); // footprint overlaps hole
    assert_eq!(classify(65, 93, 0.), Cell::Clear); // near but outside hole
    assert_eq!(classify(65, 93, 4.), Cell::Excluded); // eroded margin
    assert_eq!(classify(284, 120, 4.), Cell::Excluded); // margin reaches cut
    assert_eq!(classify(284, 120, 0.), Cell::Clear);
    assert_eq!(classify(170, 120, 4.), Cell::Attenuated); // picture density is allowed
    assert_eq!(classify(120, 120, 4.), Cell::Clear); // undisturbed clear rebate
    assert_eq!(classify(120, 120, -20.), Cell::Excluded);
    assert_eq!(classify(120, 120, f64::NAN), Cell::Excluded);
}
