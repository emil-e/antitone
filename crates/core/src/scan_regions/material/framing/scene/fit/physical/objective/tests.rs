use super::*;
use crate::scan_regions::material::framing::scene::fit::tests::{fixture, line};

#[test]
fn placement_prefers_full_picture_to_a_missing_strip_but_tolerates_a_sliver() {
    let score = |source_scale: u32, left, edge_score| {
        let frame = PictureGeometry {
            size: [100, 100],
            angle: 0.,
            sides: [left, left + 80., 10., 90.].map(Some),
        };
        let active = [0, 0, 100 * source_scale, 100 * source_scale].into();
        let visible = visible_crop(active, &frame).unwrap();
        let candidate = Scored {
            frame,
            measured: [true, false, true, true],
            score: edge_score,
        };
        placement_score(&candidate, visible, f64::from(source_scale).powi(2))
    };
    for scale in [1, 10] {
        let inside = score(scale, 0., 0.6);
        assert!(score(scale, -15., 0.8) < inside);
        assert!(score(scale, -1., 0.61) > inside);
    }
}

#[test]
fn fine_tuning_keeps_a_distinct_placement_after_near_duplicate_leaders() {
    let candidate = |left, score| Scored {
        frame: PictureGeometry {
            size: [384, 256],
            angle: 0.,
            sides: [left, left + 240., 10., 230.].map(Some),
        },
        measured: [true; 4],
        score,
    };
    let ranked = vec![
        candidate(30., 0.9),
        candidate(31., 0.8),
        candidate(32., 0.7),
        candidate(90., 0.6),
        candidate(92., 0.5),
    ];
    let seeds = refinement_seeds(ranked);
    let left: Vec<_> = seeds
        .iter()
        .map(|seed| seed.frame.sides[0].unwrap())
        .collect();
    assert_eq!(left, [30., 31., 90.]);
}

#[test]
fn edge_reuse_preserves_clipped_profiles_and_recomputes_size_costs() {
    let bounds = [30., 350., 10., 230.];
    let (capture, _, scene) = fixture([384, 256], bounds, None, true);
    let roles = scene.roles(&capture);
    let mut edges = Edges::new(scene.base.as_ref().unwrap(), &capture, &roles);
    let frame = PictureGeometry {
        size: capture.size,
        angle: 0.,
        sides: bounds.map(Some),
    };
    let score = |edges: &mut Edges<'_>, width| {
        evaluate(edges, Some([width, 220.]), frame.clone(), [true; 4]).unwrap()
    };
    let nominal = score(&mut edges, 320.);
    let shorter = score(&mut edges, 310.);
    assert_eq!(nominal.measured, [true; 4]);
    assert_eq!(shorter.measured, nominal.measured);
    assert!(shorter.score < nominal.score);

    // The left edge hasn't moved, but its inward half now samples no picture.
    let mut narrow = frame.clone();
    narrow.sides[1] = Some(30.25);
    assert!(!edges.score(&narrow, 0).measured);
    assert!(edges.score(&frame, 0).measured);
}

#[test]
fn a_weak_line_can_place_a_rectangle_even_when_stronger_cues_compete() {
    let (capture, mut evidence, scene) = fixture([384, 256], [30., 350., 10., 230.], None, true);
    let roles = scene.roles(&capture);
    for side in ["right", "top"] {
        evidence.lines.get_mut(side).unwrap().clear();
    }
    let left = evidence.lines.get_mut("left").unwrap();
    *left = [65., 80., 95., 110.]
        .map(|bound| line(bound, true))
        .into_iter()
        .collect();
    for distractor in left.iter_mut() {
        distractor.gradient_ratio = 5.;
    }
    let fit_with = |evidence: &Evidence| {
        fit(
            &mut Edges::new(scene.base.as_ref().unwrap(), &capture, &roles),
            Cues {
                observed: None,
                lines: &[const { None }; 4],
                evidence,
                placement: Placement::default(),
            },
            [3200., 2200.],
            &|| Ok(()),
        )
        .unwrap()
    };
    assert!(fit_with(&evidence).is_none());

    evidence
        .lines
        .get_mut("left")
        .unwrap()
        .push(line(30., false));
    let best = fit_with(&evidence).expect("the weak cue nominates the true left edge");
    assert!(best.measured[0] && best.measured[3]);
    assert!((best.frame.sides[0].unwrap() - 30.).abs() <= 1.);
}

#[test]
fn an_unqualified_pair_does_not_hide_the_same_pose_from_qualified_anchors() {
    let (capture, mut evidence, scene) = fixture([384, 256], [30., 350., 10., 230.], None, true);
    evidence.lines.get_mut("left").unwrap()[0].midpoint_pixel = 44.5;
    evidence.lines.get_mut("top").unwrap()[0].midpoint_pixel = 19.5;
    let roles = scene.roles(&capture);
    let nominal = PictureGeometry {
        size: capture.size,
        angle: 0.,
        sides: [45., 350., 20., 230.].map(Some),
    };
    let scored = evaluate(
        &mut Edges::new(scene.base.as_ref().unwrap(), &capture, &roles),
        Some([305., 210.]),
        nominal,
        [true; 4],
    )
    .unwrap();
    assert_eq!(scored.measured, [false, true, false, true]);
    let best = fit(
        &mut Edges::new(scene.base.as_ref().unwrap(), &capture, &roles),
        Cues {
            observed: None,
            lines: &[const { None }; 4],
            evidence: &evidence,
            placement: Placement::default(),
        },
        [3050., 2100.],
        &|| Ok(()),
    )
    .unwrap()
    .expect("right and bottom anchor the same rectangle");
    assert!(best.measured[1] && best.measured[3]);
}

#[test]
fn roll_placement_probes_find_a_missing_line_but_need_pixel_support() {
    let (capture, mut evidence, scene) = fixture([384, 256], [30., 350., 10., 230.], None, true);
    let roles = scene.roles(&capture);
    for side in ["left", "right", "top", "bottom"] {
        evidence.lines.get_mut(side).unwrap().clear();
    }
    let place = |bottom: f64| {
        fit(
            &mut Edges::new(scene.base.as_ref().unwrap(), &capture, &roles),
            Cues {
                observed: None,
                lines: &[const { None }; 4],
                evidence: &evidence,
                placement: Placement {
                    bands: [
                        None,
                        Some([1550., 1600.]),
                        None,
                        Some([(bottom - 130.) * 10., (bottom - 126.) * 10.]),
                    ],
                    angle: 0.,
                },
            },
            [3200., 2200.],
            &|| Ok(()),
        )
        .unwrap()
    };
    assert!(
        place(243.).is_none(),
        "roll positions do not certify an edge"
    );
    let crop = place(231.).expect("the true bottom is near the roll position, not a detected line");
    assert!(crop.measured[1] && crop.measured[3]);
    assert!((crop.frame.sides[3].unwrap() - 230.).abs() <= 1.);
}

#[test]
fn one_search_keeps_the_inferred_crop_when_cut_and_refines_it_when_the_rebate_is_visible() {
    let size = [384, 256];
    let actual = [45., 350., 20., 230.];
    let source_size = [3030., 2100.]; // roll nominal right side is two cells inside the picture
    for cut in [365., 340.] {
        let (capture, mut evidence, scene) = fixture(size, actual, Some(cut), true);
        let roles = scene.roles(&capture);
        // The transition must come from the pixels, not from a native right-side cue.
        evidence.lines.get_mut("right").unwrap().clear();
        let observed = PictureGeometry {
            size,
            angle: 0.,
            sides: [Some(45.), None, Some(20.), Some(230.)],
        };
        let choice = fit(
            &mut Edges::new(scene.base.as_ref().unwrap(), &capture, &roles),
            Cues {
                observed: Some(&observed),
                lines: &[const { None }; 4],
                evidence: &evidence,
                placement: Placement::default(),
            },
            source_size,
            &|| Ok(()),
        )
        .unwrap()
        .expect("three sides and dimensions nominate an editable proposal");
        if cut > actual[1] {
            assert!(choice.measured[1]);
            assert!((choice.frame.sides[1].unwrap() - actual[1]).abs() <= 1.);
        } else {
            assert!(
                !choice.measured[1],
                "film termination cannot certify a picture edge"
            );
            assert!((choice.frame.sides[1].unwrap() - 348.).abs() <= 1.);
        }
    }
}
