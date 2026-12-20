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
        assert!(editor.document.lut.pending.is_some());
        assert!(!editor.editing());
        assert!(!editor.workspace_input.is_blocked());
        assert!(!editor.interaction_blocked());
    });
    call
}

fn finish(app: &mut TestApplication<'_, Editor>, call: Call) {
    call.finish();
    app.run_until(Duration::from_secs(15), |editor| {
        editor.document.lut.pending.is_none()
    });
}

#[test]
fn superseding_an_import_preserves_subsequent_reproduction_and_grade_edits() {
    let (editor, scheduler) = tests::editor();
    let chosen = tests::asset(0.7);
    let print = Selection::BlackAndWhitePrint(monochrome::Paper::default().into());
    with_application(editor, |app| {
        let retired = pending(app, Source::Loaded(tests::asset(0.3)));
        app.update(|editor| editor.select_reproduction(Some(print)));
        let replacement = pending(app, Source::Loaded(chosen.clone()));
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
            assert_eq!(
                editor.document.accepted().project.rendering.lut,
                Some(chosen)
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
fn a_prepared_result_rejects_a_later_live_edit_without_cancelling_it_or_retrying_on_release() {
    let (editor, scheduler) = tests::editor();
    with_application(editor, |app| {
        let call = pending(app, Source::Loaded(tests::asset(0.7)));
        let before = app.read(|editor| editor.document.accepted().project.clone());
        let mut edit = app.update(|editor| editor.edit_project("Live control").unwrap());
        edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.5)
            .unwrap();
        finish(app, call);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(edit.preview().active());
            assert!(
                editor
                    .dialogs
                    .message()
                    .unwrap()
                    .details
                    .contains("finish or cancel the current edit")
            );
        });
        app.update(|editor| editor.commit_project(edit).unwrap());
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
            assert!(editor.treatments.loaded.is_empty());
        });
    });
    scheduler.close();
}
