use super::*;

fn donors(ratio: f64) -> Vec<Donor> {
    (0..5).map(|source| Donor { source, ratio }).collect()
}
#[test]
fn continuous_ordered_shapes_cover_formats_without_a_whitelist_or_reciprocal_folding() {
    // Example rectangles exercise the range, not literal camera aperture specifications.
    for (width, height) in [
        (36., 24.),
        (18., 24.),
        (65., 24.),
        (56., 41.5),
        (56., 56.),
        (69., 56.),
        (76., 56.),
        (84., 56.),
        (112., 56.),
        (168., 56.),
        (137., 43.),
    ] {
        let expected = width / height;
        let shape = fit(&donors(expected), 99).unwrap();
        assert!((shape.ratio - expected).abs() < 1e-12);
        if width < height {
            assert!(shape.ratio < 1.);
        }
    }
}

#[test]
fn own_target_never_votes_and_source_order_does_not_change_shape() {
    let mut input = donors(1.5);
    input.push(Donor {
        source: 99,
        ratio: 3.,
    });
    let shape = fit(&input, 99).unwrap();
    assert!((shape.ratio - 1.5).abs() < 1e-12);
    assert!(!shape.donors.contains(&99));
    input.reverse();
    assert_eq!(fit(&input, 99).unwrap().ratio, shape.ratio);
    let only_self = vec![Donor {
        source: 99,
        ratio: 1.5,
    }];
    assert!(fit(&only_self, 99).is_err());
}

#[test]
fn isolated_bad_donors_are_rejected_but_conflicting_roll_measurements_do_not_create_shapes() {
    let mut input = donors(1.5);
    input.push(Donor {
        source: 8,
        ratio: 2.7,
    });
    let shape = fit(&input, 99).unwrap();
    assert_eq!(shape.rejected, vec![8]);
    let input: Vec<_> = (0..6)
        .map(|source| Donor {
            source,
            ratio: if source < 3 { 1.5 } else { 0.75 },
        })
        .collect();
    assert!(fit(&input, 99).is_err());
    let mut invalid = donors(1.5);
    invalid[1].ratio = f64::NAN;
    assert!(fit(&invalid, 99).is_err());
    let mut duplicate = donors(1.5);
    duplicate.push(duplicate[0]);
    assert!(fit(&duplicate, 99).is_err());
}
