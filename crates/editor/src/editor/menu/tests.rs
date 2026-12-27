use super::*;

fn frame(editor: &mut impl crate::editor::tests::UiFixture, context: &egui::Context) {
    editor.before_frame();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            ..Default::default()
        },
        |ui| editor.ui(ui),
    );
    output.textures_delta.clear();
    editor.before_frame();
}

#[test]
fn native_history_actions_update_accepted_state_and_labels_without_worker_preparation() {
    let mut editor = super::super::tests::with_document_services(super::super::tests::fixture());
    let context = egui::Context::default();
    frame(&mut editor, &context);
    frame(&mut editor, &context);
    let before = editor.history_snapshot();
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.5;
    editor.record_edit(before.clone(), "Roll exposure", None);
    let state = editor.application_menu_state();
    assert_eq!(state.label(Action::Undo), "Undo Roll exposure");
    assert!(state.enabled(Action::Undo));
    assert!(!state.enabled(Action::Redo));
    host::App::native_menu_installed(&mut editor);
    let preparing = crate::background::testing::pause();
    host::App::menu_action(&mut editor, Action::Undo);
    crate::application::test_support::with_application(editor, |app| {
        frame(app, &context);
        app.read(|e| {
            assert!(!e.interaction_blocked());
            assert_eq!(
                e.document.accepted().project,
                before,
                "worker admission must not delay History"
            );
        });
        drop(preparing);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before, "{}", e.status);
            assert_eq!(
                e.document.accepted().project.input.film_baseline().exposure,
                0.
            );
            let state = e.application_menu_state();
            assert_eq!(state.label(Action::Undo), "Undo");
            assert_eq!(state.label(Action::Redo), "Redo Roll exposure");
            assert!(!state.enabled(Action::Undo));
            assert!(state.enabled(Action::Redo));
        });
        let preparing = crate::background::testing::pause();
        app.update(|e| {
            super::super::tests::add_ready_fixture(e);
            e.begin_crop();
            assert!(e.cropping());
            host::App::menu_action(e, Action::Redo);
        });
        frame(app, &context);
        app.read(|e| {
            assert!(!e.interaction_blocked());
            assert!(!e.cropping());
            assert_eq!(
                e.document.accepted().project.input.film_baseline().exposure,
                0.5
            );
            assert_eq!(
                e.application_menu_state().label(Action::Undo),
                "Undo Roll exposure"
            );
            assert!(!e.application_menu_state().enabled(Action::Redo));
        });
        drop(preparing);
    });
}

#[test]
fn queued_native_history_checks_current_pointer_input_before_the_menu_state_catches_up() {
    let mut editor = super::super::tests::fixture();
    let context = egui::Context::default();
    frame(&mut editor, &context);
    frame(&mut editor, &context);
    let before = editor.history_snapshot();
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.5;
    editor.record_edit(before, "Roll exposure", None);
    host::App::native_menu_installed(&mut editor);
    assert!(editor.application_menu_state().enabled(Action::Undo));
    host::App::menu_action(&mut editor, Action::Undo);
    super::super::tests::app_frame(
        &mut editor,
        &context,
        vec![egui::Event::PointerButton {
            pos: egui::pos2(0., 0.),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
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
    assert!(!editor.application_menu_state().enabled(Action::Undo));
}

#[test]
fn native_undo_and_redo_target_text_without_surrendering_document_history() {
    let mut editor = super::super::tests::fixture();
    let before = editor.history_snapshot();
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.5;
    editor.record_edit(before, "Roll exposure", None);
    let accepted = editor.document.accepted().project.clone();
    editor.menus.text_focused = true;
    let state = editor.application_menu_state();
    assert_eq!(state.label(Action::Undo), "Undo");
    assert_eq!(state.label(Action::Redo), "Redo");
    for action in [Action::Undo, Action::Redo] {
        assert!(state.enabled(action));
        host::App::menu_action(&mut editor, action);
        let events = host::App::menu_input(&mut editor, None);
        assert!(
            matches!(events.as_slice(), [egui::Event::Key { key: egui::Key::Z, pressed: true, modifiers, .. }]
            if modifiers.command && modifiers.shift == (action == Action::Redo))
        );
        assert_eq!(editor.document.accepted().project, accepted);
    }
    editor.menus.text_focused = false;
    assert_eq!(
        editor.application_menu_state().label(Action::Undo),
        "Undo Roll exposure"
    );
}

#[test]
fn native_quit_and_close_wait_for_the_document_decision() {
    for action in [Action::Quit, Action::Close] {
        let editor = super::super::tests::fixture();
        let context = egui::Context::default();
        crate::application::test_support::with_application(editor, |app| {
            frame(app, &context);
            app.update(|editor| {
                host::App::native_menu_installed(editor);
                host::App::menu_action(editor, action);
            });
            frame(app, &context);
            app.read(|editor| {
                assert!(editor.document.files.closing() && editor.dialogs.is_open());
                assert!(!editor.document.files.allow_close());
                assert!(editor.document.export.operation.is_none());
            });
        });
    }
}

#[test]
fn queued_native_import_revalidates_modal_availability_without_requiring_tool_retirement() {
    let mut editor = super::super::tests::fixture();
    let context = egui::Context::default();
    frame(&mut editor, &context);
    super::super::tests::add_ready_fixture(&mut editor);
    editor.begin_crop();
    assert!(editor.cropping());
    assert!(editor.application_menu_state().enabled(Action::AddScans));
    let block = editor.workspace_input.block();
    host::App::menu_action(&mut editor, Action::AddScans);
    frame(&mut editor, &context);
    assert!(editor.document.export.operation.is_none());
    assert!(!editor.document.files.pending());
    assert!(editor.cropping());
    drop(block);
    for action in [
        Action::New,
        Action::AddScans,
        Action::Open,
        Action::Close,
        Action::Quit,
        Action::Save,
        Action::SaveAs,
        Action::Export,
    ] {
        assert!(editor.application_menu_state().enabled(action));
    }
    editor.end_tool();
    editor.block_with_decision();
    host::App::menu_action(&mut editor, Action::Settings);
    frame(&mut editor, &context);
    assert!(editor.panel.is_none());
    assert!(editor.dialogs.is_open());
}

#[test]
fn closing_settings_preserves_the_document_and_quit_still_uses_its_guard() {
    let mut editor = super::super::tests::fixture();
    let context = egui::Context::default();
    frame(&mut editor, &context);
    frame(&mut editor, &context);
    let before = editor.document.accepted().project.clone();
    for action in [Action::Settings, Action::Close] {
        host::App::menu_action(&mut editor, action);
        frame(&mut editor, &context);
    }
    assert!(editor.panel.is_none());
    assert!(!editor.document.files.allow_close());
    assert!(!editor.document.files.pending());
    assert_eq!(editor.document.accepted().project, before);
    crate::application::test_support::with_application(editor, |app| {
        app.update(|editor| host::App::menu_action(editor, Action::Settings));
        frame(app, &context);
        app.update(|editor| host::App::menu_action(editor, Action::Quit));
        frame(app, &context);
        frame(app, &context);
        app.read(|editor| {
            assert!(editor.panel.is_none());
            assert!(editor.document.files.closing() && editor.dialogs.is_open());
            assert!(!editor.document.files.allow_close());
            assert!(editor.document.export.operation.is_none());
        });
    });
}

#[test]
fn scopes_menu_updates_the_same_preference_without_dirtying_the_project() {
    let mut editor = super::super::tests::fixture();
    let context = egui::Context::default();
    frame(&mut editor, &context);
    frame(&mut editor, &context);
    let before = editor.document.accepted().project.clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    std::fs::write(
        &path,
        r#"{
        "scopes_visible":false,
        "filmstrip_height":192.5,
        "cache_limits":{"cpu_bytes":0,"gpu_bytes":"invalid"}
    }"#,
    )
    .unwrap();
    let defaults = editor.cache_limits();
    let (store, restored) = preferences::Store::open(path.clone(), defaults).unwrap();
    editor.apply_preferences(restored);
    editor.preference_store = Some(store);
    assert!(!editor.scopes.visible);
    assert_eq!(editor.preferences.filmstrip_height, 192.5);
    assert_eq!(
        editor.cache_limits(),
        super::super::cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: defaults.gpu_bytes,
        }
    );
    let visible = editor.scopes.visible;
    host::App::menu_action(&mut editor, Action::Scopes);
    frame(&mut editor, &context);
    assert_eq!(editor.scopes.visible, !visible);
    assert_eq!(
        editor.application_menu_state().checked(Action::Scopes),
        Some(!visible)
    );
    let (_, saved) = preferences::Store::open(path, defaults).unwrap();
    assert_eq!(saved.scopes_visible, !visible);
    assert_eq!(saved.cache_limits, Some(editor.cache_limits()));
    assert_eq!(editor.document.accepted().project, before);
}
