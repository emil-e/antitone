use super::*;
use crate::platform::menu::Action;
use egui::accesskit::Role;

fn wait_welcome_layout(harness: &mut Harness<'_, Editor>) {
    // Replace the previous workspace's accessibility tree before querying its shared label.
    harness.step();
    scroll_to_control(harness, Role::Button, "Add Scans…");
}

#[test]
fn first_launch_replaces_the_workspace_without_capturing_input() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.show_startup_welcome();
            assert!(!editor.workspace_input.is_blocked());
            let state = editor.application_menu_state();
            for action in [
                Action::New,
                Action::Open,
                Action::AddScans,
                Action::Settings,
                Action::Close,
                Action::Quit,
            ] {
                assert!(
                    state.enabled(action),
                    "{action:?} should be available on Welcome"
                );
            }
        });
        wait_welcome_layout(&mut harness);
        assert!(
            harness
                .ctx
                .memory(|memory| memory.top_modal_layer().is_none())
        );
        assert!(
            harness
                .query_by_role_and_label(Role::Button, "Viewer help")
                .is_none()
        );
        let add = harness
            .get_by_role_and_label(Role::Button, "Add Scans…")
            .rect();
        assert!(add.width() < harness.ctx.content_rect().width() / 2.);
        assert!(harness.query_by_label("RECENT PROJECTS").is_none());
        save_capture(&harness.render().unwrap(), "welcome-first-launch-offscreen");

        harness.update(|editor| host::App::menu_action(editor, Action::Settings));
        wait_dialog_layout(&mut harness);
        harness.get_by_role_and_label(Role::SpinButton, "CPU cache");
        harness.key_press(egui::Key::Escape);
        wait_for(&mut harness, |editor| editor.panel.is_none());
        wait_welcome_layout(&mut harness);
        harness.read(|editor| {
            assert!(editor.welcome);
            assert!(!editor.workspace_input.is_blocked());
        });

        harness.key_press(egui::Key::Escape);
        wait_for(&mut harness, |editor| !editor.welcome);
        harness.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert!(!editor.document.dirty());
        });
    });

    editor_harness(|mut harness, _| {
        harness.update(Editor::show_startup_welcome);
        wait_welcome_layout(&mut harness);
        harness.update(host::App::request_quit);
        wait_for(&mut harness, |editor| editor.document.files.allow_close());
        harness.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert_eq!(
                host::App::quit_state(editor),
                Some(host::QuitState::Approved)
            );
        });
    });
}

#[test]
fn picker_cancellation_keeps_welcome_and_successful_import_enters_the_workspace() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.show_startup_welcome();
            editor.file_picker.file = Some(Box::pin(async move { None }));
            editor.file_picker.files = Some(Box::pin(async move { None }));
        });
        wait_welcome_layout(&mut harness);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
        harness.step();
        wait_for(&mut harness, Editor::file_command_available);
        harness.read(|editor| {
            assert!(
                editor.file_picker.file.is_none(),
                "Open shortcut reached the picker"
            );
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.welcome);
        });
        harness.update(host::App::native_menu_installed);
        harness.update(|editor| host::App::menu_action(editor, Action::AddScans));
        harness.step();
        wait_for(&mut harness, Editor::file_command_available);
        harness.read(|editor| {
            assert!(
                editor.file_picker.files.is_none(),
                "native command reached the picker"
            );
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.welcome);
            assert!(editor.document.accepted().project.sources.is_empty());
        });

        let scan = fixture("patches.dng");
        harness.update(|editor| {
            editor.file_picker.files = Some(Box::pin(async move { Some(vec![scan]) }))
        });
        harness
            .get_by_role_and_label(Role::Button, "Add Scans…")
            .click();
        wait_for(&mut harness, |editor| {
            !editor.document.accepted().project.sources.is_empty()
        });
        harness.read(|editor| {
            assert!(!editor.welcome);
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.document.dirty());
        });
    });
}

#[test]
fn welcome_open_reserves_input_before_a_competing_menu_command() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.show_startup_welcome();
            host::App::native_menu_installed(editor);
            editor.file_picker.file = Some(Box::pin(async move { None }));
            editor.file_picker.files = Some(Box::pin(async move { None }));
        });
        wait_welcome_layout(&mut harness);

        harness.update(|editor| host::App::menu_action(editor, Action::AddScans));
        // kittest advances a frame per event; use a single activation event.
        harness
            .get_by_role_and_label(Role::Button, "Open Project…")
            .click_accesskit();
        harness.step();
        harness.read(|editor| {
            assert!(editor.file_picker.file.is_none());
            assert!(editor.file_picker.files.is_some());
            assert!(editor.welcome);
        });
    });
}

#[test]
fn menu_open_rechecks_availability_after_welcome_starts_an_import() {
    editor_harness(|mut harness, _| {
        let scan = fixture("patches.dng");
        harness.update(|editor| {
            editor.show_startup_welcome();
            host::App::native_menu_installed(editor);
            editor.file_picker.file = Some(Box::pin(async move { None }));
            editor.file_picker.files = Some(Box::pin(async move { Some(vec![scan]) }));
        });
        wait_welcome_layout(&mut harness);

        harness.update(|editor| host::App::menu_action(editor, Action::Open));
        harness
            .get_by_role_and_label(Role::Button, "Add Scans…")
            .click_accesskit();
        harness.step();
        harness.read(|editor| {
            assert!(editor.file_picker.files.is_none());
            assert!(editor.file_picker.file.is_some());
        });
        wait_for(&mut harness, |editor| !editor.welcome);
        harness.read(|editor| {
            assert!(editor.file_picker.file.is_some());
            assert!(!editor.document.accepted().project.sources.is_empty());
        });
    });
}

#[test]
fn welcome_open_button_and_native_menu_use_the_same_guarded_open() {
    editor_harness(|mut harness, _| {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Saved roll.antitone");
        harness.enter(|editor, cx| {
            editor.save_project(path.clone(), crate::project::Save::New, None, cx)
        });
        wait_for(&mut harness, |editor| {
            editor.document.accepted().path.as_ref() == Some(&path)
        });
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_for(&mut harness, |editor| editor.document.dirty());
        harness.update(Editor::show_startup_welcome);
        wait_welcome_layout(&mut harness);

        let before = harness.read(|editor| editor.document.accepted().project.clone());
        for native in [false, true] {
            let chosen = path.clone();
            harness.update(|editor| {
                editor.file_picker.file = Some(Box::pin(async move { Some(chosen) }));
            });
            if native {
                harness.update(host::App::native_menu_installed);
                harness.update(|editor| host::App::menu_action(editor, Action::Open));
            } else {
                harness
                    .get_by_role_and_label(Role::Button, "Open Project…")
                    .click();
            }
            wait_for_with_timeout(&mut harness, Duration::from_secs(8), |editor| {
                editor.dialogs.is_open()
            });
            wait_dialog_layout(&mut harness);
            harness.read(|editor| {
                assert!(editor.file_picker.file.is_none());
                assert_eq!(editor.document.accepted().project, before);
                assert!(!editor.application_menu_state().enabled(Action::Open));
            });
            if !native {
                harness
                    .get_by_role_and_label(Role::Button, "Cancel")
                    .click();
                wait_for(&mut harness, |editor| {
                    !editor.document.files.pending() && !editor.dialogs.is_open()
                });
                wait_welcome_layout(&mut harness);
                harness.read(|editor| {
                    assert!(editor.welcome);
                    assert_eq!(editor.document.accepted().project, before);
                    assert!(editor.application_menu_state().enabled(Action::Open));
                });
            } else {
                harness
                    .get_by_role_and_label(Role::Button, "Discard changes")
                    .click();
                wait_for(&mut harness, |editor| !editor.document.dirty());
                harness.read(|editor| {
                    assert_eq!(editor.document.accepted().path.as_ref(), Some(&path));
                    assert!(editor.document.accepted().project.sources.is_empty());
                    assert!(!editor.welcome);
                    assert!(!editor.workspace_input.is_blocked());
                });
            }
        }
    });
}

#[test]
fn failed_recent_open_leaves_welcome_and_success_enters_the_workspace() {
    editor_harness(|mut harness, _| {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Autumn in the mountains.antitone");
        let missing = directory.path().join("Unplugged roll.antitone");
        let preferences = directory.path().join("preferences.json");
        let defaults = harness.read(Editor::cache_limits);
        harness.update(|editor| {
            editor.preference_store = Some(
                preferences::Store::open(preferences.clone(), defaults)
                    .unwrap()
                    .0,
            );
        });
        harness.enter(|editor, cx| {
            editor.save_project(path.clone(), crate::project::Save::New, None, cx)
        });
        wait_for(&mut harness, |editor| {
            editor.document.accepted().path.as_ref() == Some(&path)
        });
        harness
            .read(|editor| assert_eq!(editor.preferences.recent_projects.entries()[0].path, path));

        harness.enter(|editor, cx| {
            editor.save_project(missing.clone(), crate::project::Save::New, None, cx)
        });
        wait_for(&mut harness, |editor| {
            editor.document.accepted().path.as_ref() == Some(&missing)
        });
        std::fs::remove_file(&missing).unwrap();
        harness.update(|editor| {
            editor.new_project();
            let (store, restored) =
                preferences::Store::open(preferences.clone(), defaults).unwrap();
            editor.apply_preferences(restored);
            editor.preference_store = Some(store);
            editor.file_picker.file = Some(Box::pin(async move {
                panic!("a recent row must bypass the picker")
            }));
            editor.show_startup_welcome();
        });
        wait_welcome_layout(&mut harness);
        let name = "Autumn in the mountains";
        let add = "Add Scans…";
        assert!(
            harness
                .get_by_role_and_label(Role::Button, name)
                .rect()
                .left()
                > harness
                    .get_by_role_and_label(Role::Button, add)
                    .rect()
                    .right()
        );
        save_capture(&harness.render().unwrap(), "welcome-returning-offscreen");

        harness.set_size(egui::vec2(585., 680.));
        wait_welcome_layout(&mut harness);
        assert!(
            harness
                .get_by_role_and_label(Role::Button, name)
                .rect()
                .top()
                > harness
                    .get_by_role_and_label(Role::Button, add)
                    .rect()
                    .bottom()
        );
        let row = harness
            .get_by_role_and_label(Role::Button, "Unplugged roll")
            .rect();
        assert!(
            harness.ctx.interactive_rects_last_pass().contains(&row),
            "the resized welcome card must expose its row without scrolling when it fits"
        );
        save_capture(&harness.render().unwrap(), "welcome-narrow-offscreen");

        harness
            .get_by_role_and_label(Role::Button, "Unplugged roll")
            .click();
        wait_for_with_timeout(&mut harness, Duration::from_secs(8), |editor| {
            editor.dialogs.is_open()
        });
        wait_dialog_layout(&mut harness);
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().path, None);
            assert!(editor.welcome);
            assert!(editor.workspace_input.is_blocked());
            assert!(!editor.application_menu_state().enabled(Action::Open));
        });
        harness.get_by_role_and_label(Role::Button, "OK").click();
        wait_for(&mut harness, |editor| !editor.dialogs.is_open());
        wait_welcome_layout(&mut harness);
        harness.get_by_role_and_label(Role::Button, name).click();
        wait_for(&mut harness, |editor| {
            editor.document.accepted().path.as_ref() == Some(&path)
        });
        harness.read(|editor| {
            assert!(!editor.welcome);
            assert!(!editor.workspace_input.is_blocked());
        });
        let (_, restored) = preferences::Store::open(preferences, defaults).unwrap();
        let entries = restored.recent_projects.entries();
        assert_eq!(
            entries.iter().map(|entry| &entry.path).collect::<Vec<_>>(),
            [&path, &missing]
        );
    });
}

#[test]
fn getting_started_requests_the_online_guide_without_dismissing_welcome() {
    editor_harness(|mut harness, _| {
        harness.update(Editor::show_startup_welcome);
        wait_welcome_layout(&mut harness);
        let link = "Read the getting-started guide ↗";
        let opens_url =
            |command: &egui::OutputCommand| matches!(command, egui::OutputCommand::OpenUrl(_));

        let covering_operation = harness.update(|editor| editor.workspace_input.block());
        harness.get_by_role_and_label(Role::Link, link).click();
        harness.step();
        assert!(
            !harness
                .output()
                .platform_output
                .commands
                .iter()
                .any(opens_url)
        );
        drop(covering_operation);

        harness.get_by_role_and_label(Role::Link, link).click();
        harness.step();
        let urls: Vec<_> = harness
            .output()
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                egui::OutputCommand::OpenUrl(url) => Some(url.url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            urls,
            ["https://github.com/emil-e/antitone/blob/main/guide/getting-started.md"]
        );
        harness.read(|editor| {
            assert!(editor.welcome);
            assert!(!editor.workspace_input.is_blocked());
        });
        harness.get_by_role_and_label(Role::Button, "Add Scans…");
    });
}

#[test]
fn new_project_button_and_shortcut_leave_welcome_for_an_empty_workspace() {
    for shortcut in [false, true] {
        editor_harness(|mut harness, _| {
            harness.update(|editor| {
                editor
                    .document
                    .presentation
                    .inspector_tab
                    .set(ui::InspectorTab::Photo);
                editor.show_startup_welcome();
            });
            wait_welcome_layout(&mut harness);
            if shortcut {
                harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
            } else {
                harness
                    .get_by_role_and_label(Role::Button, "New Empty Project")
                    .click();
            }
            harness.try_run_realtime().unwrap();
            harness.read(|editor| {
                assert!(!editor.workspace_input.is_blocked());
                assert!(!editor.welcome);
                assert!(editor.document.accepted().project.sources.is_empty());
                assert_eq!(
                    editor.document.presentation.inspector_tab.get(),
                    ui::InspectorTab::Conversion
                );
            });
        });
    }
}
