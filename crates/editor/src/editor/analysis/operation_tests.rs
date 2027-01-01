use super::workflow_tests::{LIMIT, fixture};
use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    editor::{capture_loading, history::Direction},
};

fn open(app: &mut TestApplication<'_, Editor>) {
    app.enter(|editor, cx| editor.request_manual_analysis(cx));
    app.run_until(LIMIT, |editor| {
        editor.document.analysis_review().is_some() && !editor.interaction_blocked()
    });
    app.update(|editor| {
        editor.set_test_pick_region(Some(Coverage::rectangle([96, 96, 320, 320].into())))
    });
}

#[test]
fn confirmation_after_history_freezes_reviewed_areas_and_captures_the_restored_document() {
    let captures = capture_loading::CaptureLoader::new();
    let editor = fixture(captures.clone());
    let before = editor.document.accepted().project.clone();
    let mut edit = editor.edit_project("Grain").unwrap();
    edit.update(|project| project.rendering.grain.amount = 0.12)
        .unwrap();
    editor.commit_project(edit).unwrap();
    with_application(editor, |app| {
        let pending = app.read(|e| e.edit_project("Earlier command").unwrap());
        open(app);
        let (reviewed, mut reply) = app.enter(|editor, cx| {
            assert!(editor.document.editing.writer().owns(&pending));
            let reviewed = editor.document.analysis_review().unwrap().approved.clone();
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(
                editor.document.analysis_review().unwrap().approved.entries,
                reviewed.entries
            );
            let reply = testing::fitting(editor);
            editor.confirm_analysis_review(cx);
            assert!(editor.analysis_fitting(), "{}", editor.status);
            // Deliberately bypass disabled controls before the action resumes.
            // The fit owns the draft captured at confirmation.
            editor.document.edit_analysis_review(|review| {
                review.approved.entries[0].areas.picture = None;
            });
            (reviewed, reply)
        });
        let request = testing::request(app, &mut reply);
        let captured = request.areas;
        assert_eq!(captured.entries, reviewed.entries);
        assert_eq!(request.document.project, before);
        reply
            .result
            .send(Err("numerical probe completed".into()))
            .ok()
            .unwrap();
        app.run_until(LIMIT, |editor| {
            editor.document.analysis_operation().is_none()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.history_label(Direction::Undo).is_none());
            assert!(editor.document.analysis_review().is_none());
        });
    });
    captures.close();
}

#[test]
fn cancelling_the_waiting_review_allows_an_immediate_new_action_and_one_complete_accepted_edit() {
    let captures = capture_loading::CaptureLoader::new();
    let editor = fixture(captures.clone());
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        open(app);
        app.enter(|editor, cx| {
            let stopped = editor
                .document
                .analysis_operation()
                .unwrap()
                .cancelled
                .clone();
            editor.finish_pick(cx);
            assert!(stopped.is_cancelled());
            assert!(editor.document.analysis_operation().is_none());
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.history_label(Direction::Undo).is_none());
            // Start before the retired waiter gets another executor turn.
            editor.request_manual_analysis(cx);
        });
        app.run_until(LIMIT, |editor| {
            editor.document.analysis_review().is_some() && !editor.interaction_blocked()
        });
        app.enter(|editor, cx| {
            assert!(
                !editor
                    .document
                    .analysis_operation()
                    .unwrap()
                    .cancelled
                    .is_cancelled()
            );
            testing::AuthoredRebate::Roll.install(editor);
            editor.set_test_pick_region(Some(Coverage::rectangle([96, 96, 320, 320].into())));
            editor.confirm_analysis_review(cx);
        });
        app.run_until(LIMIT, |editor| {
            editor.document.analysis_operation().is_none() && !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert!(editor.document.analysis_review().is_none());
            assert!(editor.activities.view().is_none());
            assert_ne!(editor.document.accepted().project.dmin(), before.dmin());
            assert_eq!(editor.history_label(Direction::Undo), Some("Analyze roll"));
        });
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.history_label(Direction::Undo).is_none());
        });
    });
    captures.close();
}

#[test]
fn missing_review_entry_rejects_confirmation_but_partial_windows_can_grade_the_roll() {
    let captures = capture_loading::CaptureLoader::new();
    let mut editor = fixture(captures.clone());
    let first = editor.document.accepted().project.photos[0].id;
    assert_eq!(editor.document.view().id(), Some(first));
    editor.set_test_photo_settings(|photo| photo.exposure = 0.75);
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        open(app);
        app.enter(|editor, cx| {
            let reviewed = editor
                .document
                .analysis_review()
                .unwrap()
                .approved
                .entries
                .clone();
            editor.document.edit_analysis_review(|review| {
                review.approved.entries.remove(0);
            });
            editor.confirm_analysis_review(cx);
            assert!(!editor.analysis_fitting());
            assert!(editor.document.analysis_review().is_some() && !editor.interaction_blocked());
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.history_label(Direction::Undo).is_none());
            editor.document.edit_analysis_review(|review| {
                let approved = &mut review.approved;
                approved.entries = reviewed;
                approved.entries[0].areas.picture = None;
                approved.entries[1].areas.opening = None;
            });
            testing::AuthoredRebate::Roll.install(editor);
            editor.confirm_analysis_review(cx);
            assert!(editor.analysis_fitting(), "{}", editor.status);
        });
        app.run_until(LIMIT, |editor| {
            editor.document.analysis_operation().is_none() && !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert!(
                editor.status.get().starts_with("Analyzed 2"),
                "{}",
                editor.status
            );
            let project = &editor.document.accepted().project;
            assert_eq!(
                project.photo_ids().collect::<Vec<_>>(),
                before.photo_ids().collect::<Vec<_>>()
            );
            assert_ne!(project.dmin(), before.dmin());
            let layers = project
                .photo(first)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap();
            assert_eq!(layers.records()[0].adjustment.grade.exposure, 0.);
            assert!(editor.document.analysis_review().is_none());
            assert!(editor.history_label(Direction::Undo).is_some());
        });
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
    captures.close();
}

#[test]
fn reviewed_pictures_without_rebate_can_initialize_the_grade_from_shadows() {
    let captures = capture_loading::CaptureLoader::new();
    let editor = fixture(captures.clone());
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        open(app);
        app.enter(|editor, cx| {
            editor.document.edit_analysis_review(|review| {
                let approved = &mut review.approved;
                for entry in &mut approved.entries {
                    assert!(entry.areas.picture.is_some());
                    entry.areas.opening = None;
                }
            });
            editor.confirm_analysis_review(cx);
            assert!(editor.analysis_fitting(), "{}", editor.status);
        });
        app.run_until(LIMIT, |editor| {
            editor.document.analysis_operation().is_none() && !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert!(
                editor
                    .status
                    .get()
                    .contains("Estimated Dmin from picture shadows"),
                "{}",
                editor.status
            );
            assert_ne!(editor.document.accepted().project.dmin(), before.dmin());
            assert_eq!(editor.history_label(Direction::Undo), Some("Analyze roll"));
        });
    });
    captures.close();
}

#[test]
fn document_replacement_retires_a_waiting_review_without_restoring_its_retired_photo() {
    let captures = capture_loading::CaptureLoader::new();
    let editor = fixture(captures.clone());
    with_application(editor, |app| {
        open(app);
        app.enter(|editor, _| {
            let stopped = editor
                .document
                .analysis_operation()
                .unwrap()
                .cancelled
                .clone();
            editor.new_project();
            assert!(stopped.is_cancelled());
            assert!(editor.document.analysis_operation().is_none());
            assert!(editor.document.analysis_review().is_none());
        });
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        app.read(|editor| {
            assert!(editor.document.accepted().project.photos.is_empty());
            assert!(editor.document.view().id().is_none());
            assert!(editor.document.view().loaded().is_none());
            assert!(editor.history_label(Direction::Undo).is_none());
        });
    });
    captures.close();
}
