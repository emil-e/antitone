use super::*;
use crate::application::test_support::with_application;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);

#[test]
fn guarded_transition_reserves_input_before_poll_and_releases_an_abandoned_continuation() {
    let editor = crate::editor::tests::fixture();
    let accepted = editor.document.accepted().project.clone();
    assert!(editor.document.dirty());
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.guard_transition(Transition::Close, cx);
            assert!(editor.document.files.pending());
            assert!(!editor.dialogs.is_open());
            assert!(editor.workspace_input.is_blocked());
            assert!(!editor.tool_start_available());
            editor.document.files.action = None;
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert!(!editor.dialogs.is_open() && !editor.document.files.allow_close());
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(editor.tool_start_available());
        });

        app.enter(|editor, cx| editor.guard_transition(Transition::Close, cx));
        app.run_until(LIMIT, |editor| editor.dialogs.is_open());
        app.update(|editor| editor.dialogs.answer_for_test("Cancel"));
        app.run_until(LIMIT, |editor| !editor.document.files.pending());
        app.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert!(!editor.document.files.allow_close());
            assert_eq!(editor.document.accepted().project, accepted);
        });
    });
}

#[test]
fn document_replacement_cancels_close_before_poll_while_waiting_and_after_a_ready_answer() {
    for phase in 0..3 {
        let editor = crate::editor::tests::fixture();
        assert!(editor.document.dirty());
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.guard_transition(Transition::Close, cx));
            if phase > 0 {
                app.run_until(LIMIT, |editor| editor.dialogs.is_open());
            }
            if phase == 2 {
                app.update(|editor| editor.dialogs.answer_for_test("Discard changes"));
            }
            app.update(Editor::new_project);
            app.pump();
            app.read(|editor| {
                assert!(!editor.document.files.allow_close());
                assert!(!editor.document.files.pending());
                assert!(editor.document.accepted().project.sources.is_empty());
                assert_eq!(editor.dialogs.is_open(), phase == 1);
                assert_eq!(editor.workspace_input.is_blocked(), phase == 1);
            });
            if phase == 1 {
                app.update(|editor| editor.dialogs.answer_for_test("Cancel"));
                app.pump();
                app.read(|editor| {
                    assert!(!editor.document.files.allow_close());
                    assert!(!editor.workspace_input.is_blocked());
                    assert!(editor.document.accepted().project.sources.is_empty());
                });
            }
        });
    }
}

#[test]
fn untitled_close_waits_for_the_save_panel_and_cancel_preserves_the_document() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("chosen.antitone");
    let editor = crate::editor::tests::fixture();
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        for destination in [None, Some(path.clone())] {
            let (send, receive) = futures_channel::oneshot::channel();
            app.enter(|editor, cx| {
                editor.file_picker.save = Some(Box::pin(async { receive.await.unwrap() }));
                editor.file_action(FileAction::Close, cx);
            });
            app.run_until(LIMIT, |editor| editor.dialogs.is_open());
            app.update(|editor| editor.dialogs.answer_for_test("Save changes"));
            app.pump();
            app.read(|editor| {
                assert!(editor.file_picker.save.is_none());
                assert!(editor.document.files.closing() && editor.workspace_input.is_blocked());
                assert!(!editor.document.files.allow_close() && !editor.document.write.pending());
            });
            let saving = destination.is_some();
            send.send(destination).unwrap();
            app.run_until(LIMIT, |editor| !editor.document.files.pending());
            app.read(|editor| {
                assert_eq!(editor.document.files.allow_close(), saving);
                assert_eq!(editor.document.dirty(), !saving);
                assert!(!editor.workspace_input.is_blocked());
                assert_eq!(editor.document.accepted().project, accepted);
            });
            assert_eq!(path.exists(), saving);
        }
        assert_eq!(crate::project::Project::load(&path).unwrap(), accepted);
    });
}

#[test]
fn save_as_hands_the_selected_path_to_replace_confirmation_before_writing() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("existing.antitone");
    std::fs::write(&path, b"existing").unwrap();
    with_application(crate::editor::tests::fixture(), |app| {
        let project = app.read(|editor| editor.document.accepted().project.clone());
        let chosen = path.clone();
        app.enter(|editor, cx| {
            editor.file_picker.save = Some(Box::pin(async move { Some(chosen) }));
            editor.file_action(FileAction::SaveAs, cx);
        });
        app.run_until(LIMIT, |editor| editor.dialogs.is_open());
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
        app.update(|editor| editor.dialogs.answer_for_test("Replace project"));
        assert!(app.read(|editor| editor.workspace_input.is_blocked()));
        app.run_until(LIMIT, |editor| !editor.document.files.pending());
        assert_eq!(crate::project::Project::load(&path).unwrap(), project);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().path.as_ref(), Some(&path));
            assert!(editor.file_command_available());
        });
    });
}

#[test]
fn replacing_the_document_retires_a_ready_save_as_result() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("stale.antitone");
    let (send, receive) = futures_channel::oneshot::channel();
    with_application(crate::editor::tests::fixture(), |app| {
        app.enter(|editor, cx| {
            editor.file_picker.save = Some(Box::pin(async { receive.await.unwrap() }));
            editor.file_action(FileAction::SaveAs, cx);
            assert!(editor.workspace_input.is_blocked());
        });
        app.pump();
        send.send(Some(path.clone())).unwrap();
        app.update(Editor::new_project);
        app.pump();
        app.read(|editor| {
            assert!(editor.file_command_available());
            assert!(!editor.document.write.pending());
            assert!(editor.document.accepted().path.is_none());
        });
        assert!(!path.exists());
    });
}

#[test]
fn failed_save_retains_input_across_the_notice_and_dirty_transition_reprompt() {
    let editor = crate::editor::tests::fixture();
    let accepted = editor.document.accepted().project.clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory
        .path()
        .join("missing-parent")
        .join("project.antitone");
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(Transition::New),
                cx,
            );
            assert!(editor.workspace_input.is_blocked());
        });
        app.run_until(LIMIT, |editor| {
            !editor.document.write.pending() && editor.dialogs.is_open()
        });
        app.read(|editor| {
            assert!(editor.document.files.pending());
            assert!(editor.workspace_input.is_blocked());
            assert!(!editor.tool_start_available());
            assert_eq!(editor.document.accepted().project, accepted);
        });
        app.update(|editor| editor.dialogs.answer_for_test("OK"));
        app.pump();
        app.read(|editor| {
            assert!(editor.document.files.pending() && editor.dialogs.is_open());
            assert!(editor.workspace_input.is_blocked());
        });
        app.update(|editor| editor.dialogs.answer_for_test("Cancel"));
        app.run_until(LIMIT, |editor| !editor.document.files.pending());
        app.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.tool_start_available());
            assert_eq!(editor.document.accepted().project, accepted);
        });
        assert!(!path.exists());
    });
}

#[test]
fn a_completed_save_keeps_the_transition_reserved_until_an_unread_notice_is_answered() {
    let editor = crate::editor::tests::fixture();
    let accepted = editor.document.accepted().project.clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("project.antitone");
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(Transition::Close),
                cx,
            );
            editor.report_failure(
                crate::editor::tests::FailureCase::Export,
                "Independent notice".into(),
            );
        });
        app.run_until(LIMIT, |editor| !editor.document.write.pending());
        app.read(|editor| {
            assert!(editor.document.files.pending() && editor.dialogs.is_open());
            assert!(editor.workspace_input.is_blocked());
            assert!(!editor.tool_start_available());
            assert!(!editor.document.files.allow_close());
            assert!(!editor.document.dirty());
        });
        assert_eq!(crate::project::Project::load(&path).unwrap(), accepted);

        app.update(|editor| editor.dialogs.answer_for_test("OK"));
        app.run_until(LIMIT, |editor| {
            editor.document.files.allow_close() && !editor.document.files.pending()
        });
        app.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert_eq!(editor.document.accepted().project, accepted);
        });
    });
}
