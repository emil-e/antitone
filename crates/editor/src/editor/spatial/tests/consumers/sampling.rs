use super::*;
use crate::coverage::Coverage;
use crate::project_fixtures::ProjectFixture;

#[test]
fn film_edge_exclusion_survives_authored_review_and_failure_preserves_the_accepted_grade() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let mut metadata = supplied(&mut editor);
    // Leave film for Dmin, but too little film within either authored picture
    // window to estimate the dense tail, even when their samples are pooled.
    for source in &mut metadata.groups[0].sources {
        source.film = Some(Region {
            angle: 0.,
            skew: 0.,
            boundaries: [
                Boundary::Measured {
                    plane: [1., 0., 400.],
                },
                Boundary::Unknown,
                Boundary::Unknown,
                Boundary::Unknown,
            ],
        });
    }
    let inputs = editor.document.spatial_inputs();
    let scope = &mut editor.document;
    let pending = scope.spatial.begin().unwrap();
    assert!(
        scope
            .spatial
            .publish(pending, metadata.clone(), &scope.state.project, &inputs)
            .unwrap()
    );
    let accepted = editor.document.state.project.clone();
    let dirty = editor.document.dirty();
    let undo = editor.history_label(history::Direction::Undo);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_analysis(cx));
        app.run_until(LIMIT, |editor| {
            editor.document.spatial_preparing.is_none() && !editor.analysis_preparing()
        });
        app.enter(|editor, cx| {
            let review = editor.document.analysis_review_mut().unwrap();
            let opening = Coverage::rectangle(analysis::rect([8, 8, 496, 496]));
            let picture = Coverage::rectangle(analysis::rect([96, 96, 320, 320]));
            for entry in &mut review.approved.entries {
                entry.areas.edit_opening(opening);
                entry.areas.edit_picture(picture);
            }
            editor.confirm_analysis_review(cx);
        });
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        app.read(|editor| {
            assert!(
                editor.status.contains("too few eligible roll picture samples for the dense tail"),
                "{}", editor.status
            );
            assert!(editor.document.analysis_review().is_none());
            assert_eq!(
                editor.document.state.project, accepted,
                "insufficient interior must not accept areas, skip a photograph or install a partial grade"
            );
            assert_eq!(editor.document.dirty(), dirty);
            assert_eq!(editor.history_label(history::Direction::Undo), undo);
            assert_eq!(*editor.document.spatial.ready(), metadata);
        });
    });
    scheduler.close();
}

#[test]
fn nominal_crop_applies_across_missing_film_and_analyze_keeps_that_framing() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let mut metadata = supplied(&mut editor);
    let rebate = analysis::testing::AuthoredRebate::Roll.metadata(&editor.document.capture());
    let peer = &mut metadata.groups[0].sources[1];
    // The clipped photo still supplies geometry; a supporting peer supplies the roll's Dmin.
    peer.sampling = rebate
        .groups
        .iter()
        .flat_map(|group| &group.sources)
        .find(|row| row.input.source == peer.input.source)
        .unwrap()
        .sampling
        .clone();
    let source = &mut metadata.groups[0].sources[0];
    source.observation.as_mut().unwrap().boundaries[0] = Boundary::Unknown;
    source.picture.as_mut().unwrap().boundaries[0] = Boundary::Inferred {
        plane: [1., 0., 96.],
    };
    source.film = Some(Region {
        angle: 0.,
        skew: 0.,
        boundaries: [
            Boundary::Measured {
                plane: [1., 0., 200.],
            },
            Boundary::Unknown,
            Boundary::Unknown,
            Boundary::Unknown,
        ],
    });
    metadata.groups[0].common_size = CommonSize::fit(&metadata.groups[0].sources);
    let inputs = editor.document.spatial_inputs();
    let scope = &mut editor.document;
    let pending = scope.spatial.begin().unwrap();
    assert!(
        scope
            .spatial
            .publish(pending, metadata.clone(), &scope.state.project, &inputs)
            .unwrap()
    );
    editor.auto_crop_margin = 0.;
    let before = editor.document.state.project.clone();
    let target = before.sources[0].id;
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.project.source_ids().collect::<Vec<_>>(),
                "Whole roll",
                cx,
            )
        });
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.enter(|editor, _| editor.finish_auto_crop(true));
        app.run_until(LIMIT, |editor| !editor.document.auto_crop.reviewing());
        let accepted = app.read(|editor| {
            let crop = editor
                .document
                .project
                .source(target)
                .unwrap()
                .crop
                .expect("nominal crop applied despite missing film");
            assert_eq!(
                crop.region([8, 8, 496, 496].into()).unwrap(),
                analysis::rect([96, 96, 320, 320])
            );
            assert_eq!(editor.document.state.project.dmin(), before.dmin());
            assert_eq!(*editor.document.spatial.ready(), metadata);
            editor.document.state.project.clone()
        });
        app.enter(|editor, cx| editor.request_analysis(cx));
        app.run_until(LIMIT, |editor| {
            editor.document.spatial_preparing.is_none() && !editor.analysis_preparing()
        });
        app.enter(|editor, cx| {
            let review = editor.document.analysis_review_mut().unwrap();
            let whole_scan = Coverage::rectangle(analysis::rect([8, 8, 496, 496]));
            for entry in &mut review.approved.entries {
                entry.areas.edit_opening(whole_scan);
                entry.areas.edit_picture(whole_scan);
            }
            editor.confirm_analysis_review(cx);
        });
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        app.read(|editor| {
            assert!(editor.status.contains("Analyzed"), "{}", editor.status);
            assert!(editor.document.state.project.dmin().is_some());
            assert_eq!(
                editor.document.state.project.source(target).unwrap().crop,
                accepted.source(target).unwrap().crop,
                "analysis material support cannot trim the photographic crop"
            );
            assert_eq!(*editor.document.spatial.ready(), metadata);
        });
    });
    scheduler.close();
}

#[test]
fn analyze_uses_an_independent_shared_picture_inset() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let mut metadata = supplied(&mut editor);
    for row in &mut metadata.groups[0].sources {
        assert_eq!(row.input.development.layout.active_area, [8, 8, 496, 496]);
        let picture = Region {
            angle: 0.,
            skew: 0.,
            boundaries: [
                [1., 0., 120.],
                [-1., 0., -392.],
                [0., 1., 128.],
                [0., -1., -384.],
            ]
            .map(|plane| Boundary::Measured { plane }),
        };
        row.observation = Some(picture.clone());
        row.picture = Some(picture);
    }
    metadata.groups[0].common_size = CommonSize::fit(&metadata.groups[0].sources);
    let inputs = editor.document.spatial_inputs();
    let scope = &mut editor.document;
    let request = scope.spatial.begin().unwrap();
    assert!(
        scope
            .spatial
            .publish(request, metadata.clone(), &scope.state.project, &inputs)
            .unwrap()
    );
    let accepted = editor.document.state.project.clone();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_analysis(cx));
        app.run_until(LIMIT, |editor| {
            editor.document.spatial_preparing.is_none() && !editor.analysis_preparing()
        });
        app.read(|editor| {
            let review = editor
                .document
                .analysis_review()
                .expect("shared-prepared sampling review");
            // The measured bounds are x=120..392, y=128..384. The sampling margin
            // rounds to two source pixels per side on this fixture.
            let expected = [[122., 130.], [390., 130.], [390., 382.], [122., 382.]];
            for entry in &review.approved.entries {
                assert_eq!(entry.areas.picture, Some(expected));
                assert!(!entry.areas.picture_edited);
            }
            assert_eq!(*editor.document.spatial.ready(), metadata);
            assert_eq!(editor.document.state.project, accepted);
        });
    });
    scheduler.close();
}
