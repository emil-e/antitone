use super::*;
use crate::application::test_support::with_application;
use std::{path::Path, time::Duration};

#[test]
#[ignore = "requires a scan and its developed-transmission reference JSON"]
fn native_matches_reference() {
    let path = std::env::var("ANTITONE_DUST_TEST_RAW").unwrap();
    let reference = std::env::var("ANTITONE_DUST_REFERENCE").unwrap();
    let crop = std::env::var("ANTITONE_DUST_REFERENCE_CROP")
        .ok()
        .map(|s| serde_json::from_str(&s).unwrap());
    let source = crate::scan::DevelopedSource::open(Path::new(&path), Some([1.; 4])).unwrap();
    let composition = crate::geometry::Composition::with_crop(
        source.area(),
        Default::default(),
        Default::default(),
        crop,
    )
    .unwrap();
    let expected: Vec<cells::SourceSuggestion> =
        serde_json::from_slice(&std::fs::read(reference).unwrap()).unwrap();
    let found = cells::find(&source, composition, &Cancellation::default()).unwrap();
    assert_eq!(found.len(), expected.len());
    for (rank, (got, want)) in found.iter().zip(expected).enumerate() {
        assert_eq!(got.point, want.point, "rank {rank}");
        assert!(
            (got.score - want.score).abs() <= 1e-8,
            "rank {rank}: {} != {}",
            got.score,
            want.score
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires a trial RAW, registered window and frozen models"]
fn trial_groups_cover_spot_only_locations_across_sensitivity() {
    let path = std::env::var("ANTITONE_DUST_TEST_RAW").unwrap();
    let frame: [u32; 4] =
        serde_json::from_str(&std::env::var("ANTITONE_TRIAL_WINDOW").unwrap()).unwrap();
    let source = crate::scan::DevelopedSource::open(Path::new(&path), Some([1.; 4])).unwrap();
    let composition = crate::geometry::Composition::with_crop(
        source.area(),
        Default::default(),
        Default::default(),
        Some(crate::crop::Crop::from_region(frame.into())),
    )
    .unwrap();
    let cancel = Cancellation::default();
    let spots = cells::find(&source, composition, &cancel).unwrap();
    let combined =
        trial::find(&StrandModels::default(), &source, composition, &[], &cancel).unwrap();
    assert!(spots.iter().any(|p| p.score < CALIBRATED_SCORE));
    for setting in 0..=100 {
        let minimum = cutoff(f64::from(setting));
        let covered: std::collections::HashSet<_> = combined
            .iter()
            .filter(|g| g.spot_score.is_none_or(|s| s >= minimum))
            .flat_map(|g| g.members.iter().copied())
            .collect();
        for spot in spots.iter().filter(|p| p.score >= minimum) {
            assert!(
                covered.contains(&spot.point),
                "missing {:?} at {setting}",
                spot.point
            );
        }
    }
}

#[test]
fn changed_framing_prevents_stale_inspection_and_approval() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let area = editor.selected_area().unwrap();
    let original = editor.normal_canvas_composition(area).unwrap();
    let mut crop = original.crop();
    crop.size = crop.size.map(|v| v / 2);
    with_application(editor, |app| {
        let mut review = app.enter(|e, cx| Review::start(e, cx).unwrap());
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.phase.borrow(), Phase::Finding)
        });
        set_review_candidate(&review, [area.x + 1, area.y + 1]);
        review.inspect = Some([area.x + 1, area.y + 1]);
        app.enter(|e, cx| {
            e.edit_photo_geometry("Reframe", |_, c| {
                *c = Some(crop);
                Ok(())
            })
            .unwrap();
            e.restore_history(history::Direction::Undo, cx);
            assert!(review.same_frame(e));
            e.restore_history(history::Direction::Redo, cx);
            assert!(!review.same_frame(e));
            let mut view = Viewport::default();
            review.inspect(&mut view, e.normal_canvas_composition(area).unwrap());
            assert_eq!(view, Viewport::default());
            review.approve(e, cx);
            assert!(matches!(*review.phase.borrow(), Phase::Choosing(_)));
        })
    });
}

fn set_review_candidate(review: &Review, point: [u32; 2]) {
    let mut phase = review.phase.borrow_mut();
    let Phase::Choosing(choice) = &mut *phase else {
        panic!("expected a completed dust search");
    };
    choice.candidates = vec![Candidate {
        point,
        spot_score: Some(CALIBRATED_SCORE),
        members: vec![point],
        mask: None,
        outline: vec![],
        thumbnail: None,
        checked: true,
    }];
}

#[test]
fn a_late_patch_uses_the_correction_captured_before_undo() {
    use crate::flat_field::{FlatField, FlatFieldSettings};

    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor.set_dmax(Some(DVec3::splat(0.02)));
    let area = editor.selected_area().unwrap();
    let map = Arc::new(
        FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![DVec3::splat(1.15); 4],
        )
        .unwrap(),
    );
    let mut edit = editor.edit_project("Apply correction").unwrap();
    edit.update(|project| {
        *project.input.flat_field_mut().unwrap() =
            Some(FlatFieldSettings::new("reference.dng", map));
    });
    editor.commit_project(edit).unwrap();

    with_application(editor, |app| {
        let mut review = app.enter(|e, cx| Review::start(e, cx).unwrap());
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.phase.borrow(), Phase::Finding)
        });
        let point = [area.x + area.width / 2, area.y + area.height / 2];
        set_review_candidate(&review, point);
        let ui = egui::Context::default();
        app.enter(|e, cx| {
            assert!(e.document.project.input.flat_field().is_some());
            e.restore_history(history::Direction::Undo, cx);
            assert!(e.document.project.input.flat_field().is_none());
            assert!(review.same_frame(e));
            review.request_patches(vec![(0, point)], &ui, cx);
        });
        app.run_until(Duration::from_secs(30), |_| {
            review
                .thumbnails
                .as_ref()
                .is_some_and(|task| task.is_finished())
        });
        let phase = review.phase.borrow();
        let Phase::Choosing(choice) = &*phase else {
            panic!("expected an open review");
        };
        match &choice.candidates[0].thumbnail {
            Some(Ok(_)) => (),
            Some(Err(reason)) => panic!("patch failed after correction undo: {reason}"),
            None => panic!("patch completion was not published"),
        }
    });
}

#[test]
fn authored_dng_finishes_review_without_modifying_the_project() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor.set_dmax(Some(DVec3::splat(0.02)));
    with_application(editor, |app| {
        let before = app.read(|e| e.document.state.project.clone());
        let review = app.enter(|e, cx| Review::start(e, cx).unwrap());
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.phase.borrow(), Phase::Finding)
        });
        assert!(
            matches!(*review.phase.borrow(), Phase::Choosing(_)),
            "{}",
            app.read(|e| e.status.clone())
        );
        assert_eq!(before, app.read(|e| e.document.state.project.clone()));
    });
}

#[test]
fn approved_defects_are_independent_repairs_created_in_one_edit() {
    let mut editor = crate::editor::tests::authored_fixture(&["dust-pair.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor.set_dmax(Some(DVec3::splat(0.02)));
    editor.document.source = false;
    let source = editor.document.visit.current_source.unwrap();
    with_application(editor, |app| {
        let before = app.read(|e| e.document.state.project.clone());
        let mut review = app.enter(|e, cx| Review::start(e, cx).unwrap());
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.phase.borrow(), Phase::Finding)
        });
        review.sensitivity = 100.;
        app.enter(|e, cx| review.approve(e, cx));
        app.run_until(Duration::from_secs(30), |_| !review.active());
        app.enter(|e, cx| {
            let repairs = e.dust_repairs(source).unwrap().repairs();
            assert_eq!(repairs.len(), 2, "{}", e.status);
            for point in [[96, 96], [224, 128]] {
                assert!(
                    repairs
                        .iter()
                        .any(|r| r.origin == RepairOrigin::Detected && r.mask.contains(point))
                );
            }
            let (first, second) = (repairs[0].id, repairs[1].clone());
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Detected dust repairs")
            );
            e.begin_dust_cleanup();
            e.select_dust_repair(first);
            e.delete_selected_dust_repair();
            assert_eq!(e.dust_repairs(source).unwrap().repairs(), &[second]);
            e.restore_history(history::Direction::Undo, cx);
            assert_eq!(e.dust_repairs(source).unwrap().repairs().len(), 2);
            e.restore_history(history::Direction::Undo, cx);
            assert_eq!(e.document.state.project, before);
        });
    });
}

#[test]
fn threshold_includes_the_boundary_and_can_show_none() {
    let candidates = [CALIBRATED_SCORE, MIN_SCORE].map(|score| Candidate {
        spot_score: Some(score),
        members: vec![[1, 1]],
        mask: None,
        outline: vec![],
        checked: true,
        point: [1, 1],
        thumbnail: None,
    });
    assert_eq!(visible_indices(&candidates, 0.).count(), 0);
    assert_eq!(visible_indices(&candidates, 50.).count(), 1);
    assert_eq!(visible_indices(&candidates, 100.).count(), 2);
}

#[test]
fn tightening_spot_admission_keeps_strands_and_does_not_retarget_checked_items() {
    let items = [
        Some(CALIBRATED_SCORE + 3.),
        Some(CALIBRATED_SCORE),
        None,
        Some(MIN_SCORE),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, spot_score)| Candidate {
        point: [i as u32, 0],
        spot_score,
        checked: i != 0,
        members: vec![],
        mask: None,
        outline: vec![],
        thumbnail: None,
    })
    .collect::<Vec<_>>();
    let checked = |s| {
        Review::checked(&items, s)
            .map(|(rank, c)| (rank, c.point[0]))
            .collect::<Vec<_>>()
    };
    assert_eq!(checked(0.), [(2, 2)]);
    assert_eq!(checked(50.), [(2, 1), (3, 2)]);
    assert_eq!(checked(100.), [(2, 1), (3, 2), (4, 3)]);
}

#[test]
#[ignore = "requires GPU and private ANTITONE_DUST_TEST_RAW"]
fn private_scan_review_approval_and_single_undo() {
    let path = std::env::var("ANTITONE_DUST_TEST_RAW").unwrap();
    let mut editor = crate::editor::tests::authored_fixture(&[&path]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor.set_dmax(Some(DVec3::splat(0.02)));
    editor.document.source = false;
    with_application(editor, |app| {
        let before = app.read(|e| e.document.state.project.clone());
        let mut review = app.enter(|e, cx| Review::start(e, cx).unwrap());
        app.run_until(Duration::from_secs(90), |_| {
            !matches!(*review.phase.borrow(), Phase::Finding)
        });
        let selected = match &*review.phase.borrow() {
            Phase::Choosing(Choosing { candidates: c, .. }) => {
                assert!(
                    c.iter()
                        .filter(|c| c.spot_score.is_some_and(|s| s >= CALIBRATED_SCORE))
                        .count()
                        >= 3
                );
                assert!(c.windows(2).all(|p| p[0].spot_score >= p[1].spot_score));
                c.iter()
                    .enumerate()
                    .take(12)
                    .map(|(i, c)| (i + 1, c.point, c.mask.clone()))
                    .collect()
            }
            _ => panic!("{}", app.read(|e| e.status.clone())),
        };
        assert_eq!(before, app.read(|e| e.document.state.project.clone()));
        let graded = app.enter(|e, cx| {
            review.apply(e, cx, selected).unwrap();
            e.photo_settings_mut().exposure += 0.5;
            e.document.state.project.clone()
        });
        assert_ne!(before, graded);
        app.run_until(Duration::from_secs(180), |_| !review.active());
        app.read(|e| {
            eprintln!("{}", e.status);
            let id = e.document.visit.current_source.unwrap();
            assert!(
                e.dust_repairs(id).unwrap().repairs().len() >= 2,
                "{}",
                e.status
            );
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        assert_eq!(graded, app.read(|e| e.document.state.project.clone()));
    });
}
