use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    colour_treatments::{monochrome, reproduction::Selection},
};
use std::time::Duration;
use testing::{Call, Gate};

pub(super) fn pending(app: &mut TestApplication<'_, Editor>, source: Source) -> Call {
    let gate = app.update(Gate::install);
    app.enter(|editor, cx| editor.select_treatment(source, cx));
    let call = gate.next(app);
    assert!(call.valid);
    app.read(|editor| {
        assert!(editor.document.rendering.pending_lut().is_some());
        assert!(!editor.editing());
        assert!(!editor.workspace_input.is_blocked());
        assert!(!editor.interaction_blocked());
    });
    call
}

fn finish(app: &mut TestApplication<'_, Editor>, call: Call) {
    call.finish();
    app.run_until(Duration::from_secs(15), |editor| {
        editor.document.rendering.pending_lut().is_none()
    });
}

#[test]
fn later_reproduction_and_grade_edits_supersede_a_pending_lut() {
    let (editor, scheduler) = tests::editor();
    let print = Selection::BlackAndWhitePrint(monochrome::Paper::default().into());
    with_application(editor, |app| {
        let retired = pending(app, Source::Loaded(tests::asset(0.3)));
        app.update(|editor| editor.select_reproduction(Some(print)));
        let replacement = pending(app, Source::Loaded(tests::asset(0.7)));
        assert!(retired.cancelled.is_cancelled());
        app.update(|editor| {
            assert_eq!(
                editor.document.accepted().project.rendering.reproduction,
                Some(print.record())
            );
            editor.select_reproduction(None);
            let mut edit = editor.edit_project("Later grading").unwrap();
            edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.5)
                .unwrap();
            editor.commit_project(edit).unwrap();
        });
        finish(app, replacement);
        retired.finish();
        app.pump();
        app.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.5
            );
            assert!(editor.document.accepted().project.rendering.lut.is_none());
            assert!(editor.loaded_luts().is_empty());
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Later grading")
            );
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .is_none()
            );
            assert!(!editor.dialogs.is_open());
        });
    });
    scheduler.close();
}

#[test]
fn a_prepared_lut_cannot_replace_a_later_live_preview() {
    let (editor, scheduler) = tests::editor();
    with_application(editor, |app| {
        let call = pending(app, Source::Loaded(tests::asset(0.7)));
        let mut expected = app.read(|editor| editor.document.accepted().project.clone());
        let edit = app.read(Editor::preview_exposure);
        finish(app, call);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, expected);
            assert!(editor.loaded_luts().is_empty());
            editor.commit_project(edit).unwrap();
            expected.grade.exposure += 0.5;
            assert_eq!(editor.document.accepted().project, expected);
            assert!(!editor.dialogs.is_open());
        });
    });
    scheduler.close();
}
