use super::*;
use crate::platform::menu::Action;
use egui::accesskit::Role;

#[test]
fn first_launch_blocks_workspace_but_allows_dismissal_and_quit() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.show_startup_welcome();
            // Reservation applies before the next paint, even before egui knows about the modal.
            assert!(editor.workspace_input.is_blocked());
            let state = editor.application_menu_state();
            assert!(state.enabled(Action::New));
            assert!(state.enabled(Action::Close));
            assert!(state.enabled(Action::Quit));
            assert!(!state.enabled(Action::Settings));
            assert!(!state.enabled(Action::Save));
        });
        wait_dialog_layout(&mut harness);
        assert!(
            !harness
                .get_by_role_and_label(Role::Button, "Add Scans…")
                .accesskit_node()
                .is_disabled()
        );
        let modal = harness.ctx.memory(|memory| {
            let layer = memory.top_modal_layer().expect("welcome modal");
            memory.area_rect(layer.id).expect("modal bounds")
        });
        assert!(modal.width() < harness.ctx.content_rect().width() / 2.);
        assert!(harness.query_by_label("RECENT PROJECTS").is_none());
        assert!(harness.query_by_label("YOUR FIRST ROLL").is_none());
        save_capture(&harness.render().unwrap(), "welcome-first-launch-offscreen");

        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.application_menu_state().enabled(Action::Save));
            assert!(editor.panel.is_none());
            assert!(!editor.document.dirty());
        });
    });

    editor_harness(|mut harness, _| {
        harness.update(Editor::show_startup_welcome);
        wait_dialog_layout(&mut harness);
        harness.update(host::App::request_quit);
        wait_for(&mut harness, |editor| editor.allow_close);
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
fn welcome_picker_cancellation_preserves_the_panel_and_accepting_scans_hands_off() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.show_startup_welcome();
            editor.picker_results.project = Some(Box::new(|| None));
            editor.picker_results.scans = Some(Box::new(|| None));
        });
        wait_dialog_layout(&mut harness);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::O);
        harness.step();
        harness.read(|editor| {
            assert!(
                editor.picker_results.project.is_none(),
                "Open shortcut reached the picker"
            );
            assert!(editor.workspace_input.is_blocked());
            assert!(editor.panel.is_some());
        });
        harness.update(host::App::native_menu_installed);
        harness.update(|editor| host::App::menu_action(editor, Action::AddScans));
        harness.step();
        harness.read(|editor| {
            assert!(
                editor.picker_results.scans.is_none(),
                "native command reached the picker"
            );
            assert!(editor.workspace_input.is_blocked());
            assert!(editor.panel.is_some());
            assert!(editor.document.project.sources.is_empty());
        });

        let scan = fixture("patches.dng");
        harness.update(|editor| editor.picker_results.scans = Some(Box::new(|| Some(vec![scan]))));
        harness
            .get_by_role_and_label(Role::Button, "Add Scans…")
            .click();
        wait_for(&mut harness, |editor| {
            !editor.document.project.sources.is_empty()
        });
        harness.read(|editor| {
            assert!(editor.panel.is_none());
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.document.dirty());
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
            editor.document.path.as_ref() == Some(&path)
        });
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_for(&mut harness, |editor| editor.document.dirty());
        harness.update(Editor::show_startup_welcome);
        wait_dialog_layout(&mut harness);

        let before = harness.read(|editor| editor.document.project.clone());
        for native in [false, true] {
            let chosen = path.clone();
            harness.update(|editor| {
                editor.picker_results.project = Some(Box::new(|| Some(chosen)));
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
                assert!(editor.picker_results.project.is_none());
                assert_eq!(editor.document.project, before);
                assert!(!editor.application_menu_state().enabled(Action::Open));
            });
            if !native {
                harness
                    .get_by_role_and_label(Role::Button, "Cancel")
                    .click();
                wait_for(&mut harness, |editor| {
                    !editor.document.files.pending() && !editor.dialogs.is_open()
                });
                wait_dialog_layout(&mut harness);
                harness.read(|editor| {
                    assert_eq!(editor.document.project, before);
                    assert!(editor.application_menu_state().enabled(Action::Open));
                });
            } else {
                harness
                    .get_by_role_and_label(Role::Button, "Discard changes")
                    .click();
                wait_for(&mut harness, |editor| !editor.document.dirty());
                harness.read(|editor| {
                    assert_eq!(editor.document.path.as_ref(), Some(&path));
                    assert!(editor.document.project.sources.is_empty());
                    assert!(editor.panel.is_none());
                    assert!(!editor.workspace_input.is_blocked());
                });
            }
        }
    });
}

#[test]
fn recent_rows_restore_after_a_failed_open_and_open_the_selected_project() {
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
            editor.document.path.as_ref() == Some(&path)
        });
        harness
            .read(|editor| assert_eq!(editor.preferences.recent_projects.entries()[0].path, path));

        harness.enter(|editor, cx| {
            editor.save_project(missing.clone(), crate::project::Save::New, None, cx)
        });
        wait_for(&mut harness, |editor| {
            editor.document.path.as_ref() == Some(&missing)
        });
        std::fs::remove_file(&missing).unwrap();
        harness.update(|editor| {
            editor.new_project();
            let (store, restored) =
                preferences::Store::open(preferences.clone(), defaults).unwrap();
            editor.apply_preferences(restored);
            editor.preference_store = Some(store);
            editor.picker_results.project =
                Some(Box::new(|| panic!("a recent row must bypass the picker")));
            editor.show_startup_welcome();
        });
        wait_dialog_layout(&mut harness);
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
        wait_dialog_layout(&mut harness);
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
            "the resized dialog must expose its row without scrolling when it fits"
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
            assert_eq!(editor.document.path, None);
            assert!(editor.workspace_input.is_blocked());
            assert!(!editor.application_menu_state().enabled(Action::Open));
        });
        harness.get_by_role_and_label(Role::Button, "OK").click();
        wait_for(&mut harness, |editor| !editor.dialogs.is_open());
        wait_dialog_layout(&mut harness);
        harness.get_by_role_and_label(Role::Button, name).click();
        wait_for(&mut harness, |editor| {
            editor.document.path.as_ref() == Some(&path)
        });
        harness.read(|editor| {
            assert!(editor.panel.is_none());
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
        wait_dialog_layout(&mut harness);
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
            assert!(editor.workspace_input.is_blocked());
            assert_eq!(
                editor.panel.as_ref().map(|panel| panel.kind),
                Some(panels::Kind::Welcome)
            );
        });
    });
}

#[test]
fn new_project_shortcut_dismisses_welcome_without_reopening_it() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.inspector_tab = ui::InspectorTab::Photo;
            editor.show_startup_welcome();
        });
        wait_dialog_layout(&mut harness);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.panel.is_none());
            assert!(editor.document.project.sources.is_empty());
            assert_eq!(editor.inspector_tab, ui::InspectorTab::Conversion);
        });
    });
}
