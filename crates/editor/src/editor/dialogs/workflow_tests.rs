use super::super::tests::{add_ready_fixture, app_frame, fixture};
use super::super::ui::test_support::pointer;
use super::*;
use crate::editor::*;

#[test]
fn save_failure_survives_status_updates_and_acknowledgement_preserves_the_pending_decision() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("occupied.antitone");
    std::fs::write(&path, b"keep existing bytes").unwrap();
    crate::application::test_support::with_application(fixture(), |app| {
        let before = app.read(|editor| editor.document.accepted().project.clone());
        app.enter(|editor, cx| {
            editor.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(Transition::Close),
                cx,
            )
        });
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.document.write.pending()
        });
        app.update(|editor| {
            assert_eq!(
                editor.dialogs.message().unwrap().title,
                FailureCase::Save.title()
            );
            let details = editor.dialogs.message().unwrap().details.clone();
            assert!(!details.is_empty());
            assert!(editor.document.files.closing());
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.document.dirty());
            editor.status.set("Unrelated progress or success");
            assert_eq!(editor.dialogs.message().unwrap().details, details);
            let context = egui::Context::default();
            app_frame(editor, &context, vec![]);
            let labels = app_frame(editor, &context, vec![]);
            assert!(
                labels
                    .iter()
                    .any(|(label, _)| label == "Could not save project")
            );
            assert!(!labels.iter().any(|(label, _)| label == "Save changes"));
            editor.dialogs.answer_for_test("OK");
            assert!(!editor.document.files.allow_close());
        });
        app.pump();
        app.update(|editor| {
            assert!(editor.dialogs.is_open() && editor.document.files.closing());
            editor.dialogs.answer_for_test("Cancel");
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.document.files.allow_close() && !editor.document.files.pending())
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"keep existing bytes");
    });
}

#[test]
fn unavailable_output_services_report_failure_and_keep_accepted_state() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let before = editor.document.accepted().project.clone();
    let source = editor.document.view().id();
    let view = (
        editor.document.view().viewport(),
        editor.document.view().showing_source(),
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.export(
                "output.exr".into(),
                OutputFormat::Exr(ExrPrecision::Full),
                Overwrite::Refuse,
                cx,
            )
        });
        assert!(app.read(|e| e.document.export.operation.is_some()));
        app.run_until(Duration::from_secs(5), |e| {
            e.document.export.operation.is_none()
        });
        app.read(|editor| {
            assert_eq!(
                editor.dialogs.message().unwrap().title,
                FailureCase::Export.title()
            );
            assert_eq!(
                editor.dialogs.message().unwrap().details,
                "Export services unavailable"
            );
            assert!(!editor.interaction_blocked() && !editor.document.write.pending());
            assert!(editor.document.flat_edit().is_none());
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.document.view().id(), source);
            assert_eq!(editor.document.view().showing_source(), view.1);
            assert_eq!(editor.document.view().viewport().zoom, view.0.zoom);
        });
    });
}

#[test]
fn unavailable_reference_preparation_restores_working_context_and_preserves_failure() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.document.view().set_source(false);
    let before = editor.document.accepted().project.clone();
    let visit = editor.visit_lifetime();
    let path = editor
        .document
        .view()
        .loaded()
        .unwrap()
        .key()
        .path()
        .to_owned();
    let editor = crate::editor::tests::complete_reference_operation(
        editor,
        Duration::from_secs(5),
        |e, cx| e.begin_flat_edit("missing-reference.ARW".into(), None, cx),
    );
    assert_eq!(
        editor.dialogs.message().unwrap().title,
        FailureCase::FlatReference.title()
    );
    assert!(!editor.interaction_blocked() && !editor.document.write.pending());
    assert!(editor.document.flat_edit().is_none() && editor.test_pick().is_none());
    assert!(visit.is_live());
    assert_eq!(editor.document.view().loaded().unwrap().key().path(), path);
    assert!(!editor.document.view().showing_source());
    assert_eq!(editor.document.accepted().project, before);
    assert_eq!(
        editor.dialogs.message().unwrap().details,
        "Reference services unavailable"
    );
}

#[test]
fn successful_save_keeps_the_unread_notice_and_waits_before_closing() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.antitone");
    crate::application::test_support::with_application(fixture(), |app| {
        app.enter(|editor, cx| {
            editor.report_failure(FailureCase::Save, "destination unavailable".into());
            editor.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(Transition::Close),
                cx,
            );
            assert!(editor.interaction_blocked() && editor.document.write.pending());
            assert!(editor.dialogs.is_open());
        });
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.document.write.pending()
        });
        assert!(path.is_file());
        app.read(|editor| {
            assert!(!editor.document.files.allow_close() && editor.dialogs.is_open())
        });
        app.update(|editor| editor.dialogs.answer_for_test("OK"));
        app.pump();
        app.read(|editor| {
            assert!(
                editor.document.files.allow_close()
                    && editor.application_quit_state() == host::QuitState::Approved
            )
        });
    });
}

#[test]
fn successful_correction_does_not_dismiss_its_unread_failure() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    crate::application::test_support::with_application(editor, |app| {
        let before = app.read(|editor| editor.document.accepted().project.clone());
        app.enter(|editor, cx| {
            let mut rejected = editor.document.capture();
            let map = std::sync::Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    [1 << 24, 0, 1, 1],
                    [2, 2],
                    vec![DVec3::ONE; 4],
                )
                .unwrap(),
            );
            *rejected.project.input.flat_field_mut().unwrap() = Some(
                crate::flat_field::FlatFieldSettings::new("unsupported-map-coordinates.dng", map),
            );
            serde_json::to_value(&rejected.project).unwrap();
            editor.start_correction(rejected, cx);
            assert!(editor.interaction_blocked() && editor.document.flat.applying());
        });
        app.run_until(std::time::Duration::from_secs(10), |editor| {
            !editor.document.flat.applying()
        });
        let details = app.update(|editor| {
            let failure = editor.dialogs.message().unwrap();
            assert_eq!(failure.title, FailureCase::FlatCorrection.title());
            let details = failure.details.clone();
            assert!(!details.is_empty());
            assert_eq!(editor.document.accepted().project, before);
            editor.clear_lut();
            assert_eq!(editor.dialogs.message().unwrap().details, details);
            details
        });
        app.enter(|editor, cx| {
            let mut candidate = editor.document.capture();
            let photo = candidate
                .project
                .photo(candidate.project.photos[0].id)
                .unwrap();
            let map = std::sync::Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    editor.document.accepted().fixture_area(photo.id),
                    [2, 2],
                    vec![DVec3::splat(2.); 4],
                )
                .unwrap(),
            );
            let field =
                crate::flat_field::FlatFieldSettings::new(photo.source.file_name().unwrap(), map);
            *candidate.project.input.flat_field_mut().unwrap() = Some(field);
            editor.start_correction(candidate, cx);
        });
        app.run_until(std::time::Duration::from_secs(10), |editor| {
            !editor.document.flat.applying()
        });
        app.update(|editor| {
            assert!(
                editor.correction().prepared().is_some(),
                "{}",
                editor.status
            );
            assert_eq!(editor.dialogs.message().unwrap().details, details);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Correction")
            );
            editor.dialogs.answer_for_test("OK");
            assert!(!editor.dialogs.is_open());
        });
    });
}

#[test]
fn rejected_support_and_accepted_state_remain_visible_until_acknowledgement() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let reference = editor.document.view().loaded().unwrap();
    crate::editor::tests::paused_reference_fixture(&mut editor, reference, None);
    editor.set_test_pick_region(Some(
        Coverage::new(
            [[20.25, 20.], [40.25, 20.], [40.25, 40.], [20.25, 40.]]
                .map(crate::geometry::SourcePoint),
        )
        .unwrap(),
    ));
    let before = editor.document.accepted().project.clone();
    let region = editor.test_pick_region();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.apply_flat_edit(cx);
            let failure = editor.dialogs.message().unwrap();
            assert_eq!(failure.title, FailureCase::FlatSupport.title());
            assert_eq!(failure.presentation().severity, Severity::Warning);
            assert_eq!(editor.test_pick_region(), region);
            assert_eq!(editor.document.accepted().project, before);
            assert!(!editor.interaction_blocked() && !editor.document.write.pending());
            assert!(
                editor.document.flat_edit().unwrap().borrow().task.is_none()
                    && !editor.document.write.pending()
            );
            editor.clear_lut();
            assert!(editor.dialogs.is_open());

            editor.start_correction(editor.document.capture(), cx);
            assert!(
                editor.dialogs.is_open(),
                "starting a retry must retain the error"
            );
            assert!(editor.document.flat.applying());
        });
        app.run_until(std::time::Duration::from_secs(10), |editor| {
            !editor.document.flat.applying()
        });
        app.update(|editor| {
            assert_eq!(
                editor.dialogs.message().unwrap().title,
                FailureCase::FlatSupport.title()
            );
            assert_eq!(editor.document.accepted().project, before);
            editor.dialogs.answer_for_test("OK");
            assert!(!editor.dialogs.is_open());
        });
    });
}

#[test]
fn feedback_blocks_background_file_actions_and_dismissal_only_retires_the_message() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let before = editor.document.accepted().project.clone();
    assert!(editor.document.dirty());
    editor.report_failure(FailureCase::Export, "disk full".into());
    let context = egui::Context::default();
    app_frame(&mut editor, &context, vec![]);
    let labels = app_frame(&mut editor, &context, vec![]);
    app_frame(
        &mut editor,
        &context,
        vec![egui::Event::Key {
            key: egui::Key::N,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
    );
    for pressed in [true, false] {
        app_frame(
            &mut editor,
            &context,
            pointer(egui::pos2(30., 15.), pressed),
        );
    }
    assert!(editor.dialogs.is_open());
    assert!(!editor.document.files.pending());
    assert!(!editor.document.write.pending() && editor.document.export.operation.is_none());
    let point = labels
        .iter()
        .find(|(label, _)| label == "OK")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        app_frame(&mut editor, &context, pointer(point, pressed));
    }
    assert!(!editor.dialogs.is_open());
    assert_eq!(editor.document.accepted().project, before);
    assert!(!editor.document.write.pending() && editor.document.export.operation.is_none());
    assert!(!editor.document.files.pending());
    // The same command is a meaningful positive control once acknowledgement removes the blocker.
    crate::application::test_support::with_application(editor, |app| {
        app.update(|editor| {
            app_frame(
                editor,
                &context,
                vec![egui::Event::Key {
                    key: egui::Key::N,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        });
        app.enter(|editor, cx| {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1100., 800.),
                    )),
                    events: vec![egui::Event::Key {
                        key: egui::Key::N,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::COMMAND,
                    }],
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| host::App::ui(editor, ui, cx));
                },
            );
            output.textures_delta.clear();
        });
        app.pump();
        app.read(|editor| {
            assert!(editor.document.files.pending() && editor.dialogs.is_open());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}
