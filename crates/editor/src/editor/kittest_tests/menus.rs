use super::*;
use crate::platform::menu::Action;

fn native_action(harness: &mut Harness<'_, Editor>, action: Action) {
    harness.update(|editor| host::App::menu_action(editor, action));
    harness.step();
    harness.try_run_realtime().unwrap();
}

#[test]
fn menu_and_viewer_buttons_step_zoom_from_actual_size() {
    tools::calibrated_harness(|mut harness| {
        harness.update(host::App::native_menu_installed);
        harness.step();

        let zoom =
            |h: &Harness<'_, Editor>| h.read(|editor| editor.document.view().viewport().zoom);
        for (action, label, expected) in [
            (Action::ZoomIn, "Zoom in", 1.25),
            (Action::ZoomOut, "Zoom out", 0.8),
        ] {
            native_action(&mut harness, Action::ActualSize);
            assert_eq!(zoom(&harness), Some(1.));
            native_action(&mut harness, action);
            assert_eq!(zoom(&harness), Some(expected), "menu: {label}");

            harness.get_by_label("100%").click();
            harness.step();
            assert_eq!(zoom(&harness), Some(1.));
            harness.get_by_label(label).click();
            harness.step();
            assert_eq!(zoom(&harness), Some(expected), "viewer button: {label}");
        }
    });
}

#[test]
fn settings_close_discards_private_text_and_preserves_a_confirmed_cache_limit() {
    editor_harness(|mut harness, _| {
        harness.try_run_realtime().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        let defaults = harness.read(Editor::cache_limits);
        let store = preferences::Store::open(path.clone(), defaults).unwrap().0;
        harness.update(|editor| editor.preference_store = Some(store));
        let project = harness.read(|editor| editor.document.accepted().project.clone());
        harness.update(host::App::native_menu_installed);
        native_action(&mut harness, Action::Settings);
        let role = egui::accesskit::Role::SpinButton;
        harness.get_by_role_and_label(role, "CPU cache").click();
        harness.step();
        harness.event(egui::Event::Text("999".into()));
        harness.step();
        assert!(harness.ctx.text_edit_focused());
        native_action(&mut harness, Action::SelectAll);
        assert!(harness.ctx.text_edit_focused());
        harness.event(egui::Event::Text("37".into()));
        harness.step();
        assert!(!path.exists(), "editing has not committed yet");
        harness.key_press(egui::Key::Enter);
        harness.try_run_realtime().unwrap();
        harness.get_by_role_and_label(role, "CPU cache").click();
        harness.step();
        harness.event(egui::Event::Text("64".into()));
        harness.step();
        assert!(harness.ctx.text_edit_focused());
        native_action(&mut harness, Action::Close);
        harness.read(|editor| assert!(editor.panel.is_none()));
        harness.read(|editor| assert!(!editor.document.files.allow_close()));
        harness.read(|editor| assert_eq!(editor.cache_limits().cpu_bytes, 37 * cache_limits::MIB));
        let saved_limits = preferences::Store::open(path, defaults)
            .unwrap()
            .1
            .cache_limits;
        harness.read(|editor| assert_eq!(saved_limits, Some(editor.cache_limits())));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
    });
}

#[test]
fn disk_limit_trims_the_shared_preview_directory_and_reset_restores_the_default() {
    use crate::source::source_proxies::disk::DiskCache;
    use egui::accesskit::Role;

    editor_harness(|mut harness, _| {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        let defaults = harness.read(Editor::cache_limits);
        let store = preferences::Store::open(path.clone(), defaults).unwrap().0;
        let preview = directory.path().join("old.camera16");
        std::fs::write(&preview, [1; 16]).unwrap();
        harness.update(|editor| {
            editor.preference_store = Some(store);
            let disk = DiskCache::at(directory.path().into());
            editor.set_source_backend(editor.source_backend.clone(), Some(disk.clone()));
            editor.document.thumbnails = editor.test_thumbnails(Some(disk));
        });
        harness.try_run_realtime().unwrap();
        native_action(&mut harness, Action::Settings);
        let field = harness.get_by_role_and_label(Role::SpinButton, "Disk cache");
        assert_eq!(field.accesskit_node().numeric_value(), Some(4096.));
        field.click();
        harness.step();
        harness.event(egui::Event::Text("0".into()));
        harness.step();
        assert!(preview.exists());
        harness.key_press(egui::Key::Enter);
        harness.step();
        wait_for(&mut harness, |_| !preview.exists());
        let saved =
            || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved()["disk_cache_bytes"], 0);
        assert_eq!(harness.read(Editor::cache_limits), defaults);

        let restored = preferences::Store::open(path.clone(), defaults).unwrap().1;
        std::fs::write(&preview, [2; 16]).unwrap();
        harness.update(|editor| {
            let disk = DiskCache::at(directory.path().into());
            editor.set_source_backend(editor.source_backend.clone(), Some(disk.clone()));
            editor.document.thumbnails = editor.test_thumbnails(Some(disk));
            editor.apply_preferences(restored);
        });
        wait_for(&mut harness, |_| !preview.exists());
        harness.get_by_label("Reset cache limits").click();
        harness.try_run_realtime().unwrap();
        assert_eq!(saved()["disk_cache_bytes"], 4_u64 << 30);
    });
}

#[test]
fn native_paste_reaches_the_field_before_enter_commits_it() {
    editor_harness(|mut harness, _| {
        harness.try_run_realtime().unwrap();
        native_action(&mut harness, Action::Settings);
        harness
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, "CPU cache")
            .click();
        harness.step();
        for action in [Action::SelectAll, Action::Paste] {
            harness.update(|editor| host::App::menu_action(editor, action));
        }
        let input = harness.update(|editor| host::App::menu_input(editor, Some("37".into())));
        for event in input {
            harness.event(event);
        }
        harness.key_press(egui::Key::Enter);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| assert_eq!(editor.cache_limits().cpu_bytes, 37 * cache_limits::MIB));
        harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "CPU cache");
    });
}

#[test]
fn operation_failure_owns_escape_above_settings_without_closing_settings() {
    editor_harness(|mut harness, _| {
        harness.try_run_realtime().unwrap();
        native_action(&mut harness, Action::Settings);
        harness.update(|editor| {
            editor.report_failure(FailureCase::Export, "fixture export failure".into())
        });
        harness.try_run_realtime().unwrap();
        assert!(!harness.get_by_label("OK").accesskit_node().is_disabled());
        harness.read(|editor| {
            assert!(editor.workspace_input.is_blocked());
            assert!(!editor.application_menu_state().enabled(Action::Close));
        });
        native_action(&mut harness, Action::Close);
        harness.read(|editor| assert!(editor.panel.is_some() && editor.dialogs.is_open()));
        harness.key_press(egui::Key::Escape);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert!(editor.workspace_input.is_blocked());
            assert!(editor.application_menu_state().enabled(Action::Close));
        });
        harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "CPU cache");
        native_action(&mut harness, Action::Close);
        harness.read(|editor| {
            assert!(editor.panel.is_none());
            assert!(!editor.workspace_input.is_blocked());
        });
    });
}

#[test]
fn settings_escape_cancels_numeric_text_before_dismissing_the_panel() {
    editor_harness(|mut harness, _| {
        harness.try_run_realtime().unwrap();
        native_action(&mut harness, Action::Settings);
        let before = harness.read(|editor| editor.cache_limits());
        harness
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, "CPU cache")
            .click();
        harness.step();
        harness.event(egui::Event::Text("999".into()));
        harness.step();
        harness.key_press(egui::Key::Escape);
        harness.try_run_realtime().unwrap();
        harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "CPU cache");
        harness.read(|editor| assert_eq!(editor.cache_limits(), before));
        harness.key_press(egui::Key::Escape);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| assert!(editor.panel.is_none()));
        harness.read(|editor| assert_eq!(editor.cache_limits(), before));
    });
}

fn assert_open_url(harness: &Harness<'_, Editor>, expected: &str) {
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
    assert_eq!(urls, [expected]);
}

#[test]
fn help_opens_the_user_guide_without_covering_the_workspace() {
    editor_harness(|mut harness, _| {
        harness.update(host::App::native_menu_installed);
        harness.try_run_realtime().unwrap();
        let before = harness.read(|editor| editor.document.accepted().project.clone());

        harness.update(|editor| host::App::menu_action(editor, Action::Help));
        harness.step();
        assert_open_url(
            &harness,
            "https://github.com/emil-e/antitone/tree/main/guide",
        );
        harness.read(|editor| {
            assert!(editor.panel.is_none());
            assert!(!editor.workspace_input.is_blocked());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn about_links_open_the_project_credits_and_notices_without_dismissing_the_panel() {
    use egui::accesskit::Role;
    editor_harness(|mut harness, _| {
        harness.update(host::App::native_menu_installed);
        harness.set_size(egui::vec2(800., 600.));
        native_action(&mut harness, Action::About);

        let credit = |project, author| {
            let link = harness.get_by_role_and_label(Role::Link, project).rect();
            let name = harness.get_by_label(author).rect();
            assert!(link.right() < name.left() && name.y_range().contains(link.center().y));
            (link.left(), name.left())
        };
        let columns = credit("Antitone ↗", "© Emil Sahlén");
        assert_eq!(credit("spektrafilm ↗", "Andrea Volpato"), columns);
        assert_eq!(
            credit("Athanor 2027 ↗", "Paulo Cunha Martins · Alchemy Color"),
            columns
        );

        let close = harness.get_by_role_and_label(Role::Button, "Close").rect();
        let notices = harness
            .get_by_role_and_label(Role::Link, "Licenses and notices ↗")
            .rect();
        assert!(notices.right() < close.left() && close.y_range().contains(notices.center().y));
        for (label, destination) in [
            ("Antitone ↗", "https://github.com/emil-e/antitone"),
            (
                "spektrafilm ↗",
                "https://github.com/andreavolpato/spektrafilm",
            ),
            ("Athanor 2027 ↗", "https://github.com/alchemy-color/athanor"),
            (
                "Licenses and notices ↗",
                "https://github.com/emil-e/antitone/blob/main/NOTICE.md",
            ),
        ] {
            let link = harness.get_by_role_and_label(Role::Link, label);
            assert!(harness.ctx.content_rect().contains_rect(link.rect()));
            link.click();
            harness.step();
            assert_open_url(&harness, destination);
            harness.read(|editor| assert!(editor.panel.is_some()));
        }
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| assert!(editor.panel.is_none()));
    });
}

#[test]
fn application_panels_can_be_closed_at_both_layouts_without_editing_the_document() {
    editor_harness(|mut harness, _| {
        harness.try_run_realtime().unwrap();
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        harness.update(host::App::native_menu_installed);
        for (layout, size) in [
            ("normal", egui::vec2(1100., 800.)),
            ("narrow", egui::vec2(800., 600.)),
        ] {
            harness.set_size(size);
            for (action, name) in [(Action::Settings, "settings"), (Action::About, "about")] {
                native_action(&mut harness, action);
                let close = harness.get_by_role_and_label(egui::accesskit::Role::Button, "Close");
                assert!(!close.accesskit_node().is_disabled());
                assert!(
                    egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(close.rect())
                );
                let png = harness.render().unwrap();
                save_capture(&png, &format!("application-{name}-{layout}-offscreen"));
                harness
                    .get_by_role_and_label(egui::accesskit::Role::Button, "Close")
                    .click();
                harness.try_run_realtime().unwrap();
                harness.read(|editor| {
                    assert!(editor.panel.is_none(), "{name} did not close at {layout}")
                });
                harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
            }
        }
    });
}

#[test]
fn native_edit_actions_preserve_the_focused_numeric_control() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let role = egui::accesskit::Role::SpinButton;
        harness
            .get_by_role_and_label(role, "Exposure")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_role_and_label(role, "Exposure").click();
        harness.step();
        harness.event(egui::Event::Text("1.75".into()));
        harness.step();
        assert!(harness.ctx.text_edit_focused());
        harness.read(|editor| {
            assert!(
                editor.application_menu_state().enabled(Action::SelectAll),
                "a focused field keeps the native Edit commands available"
            )
        });
        native_action(&mut harness, Action::SelectAll);
        assert!(
            harness.ctx.text_edit_focused(),
            "a native Edit command does not surrender text focus"
        );
        harness.event(egui::Event::Text("2.25".into()));
        harness.key_press(egui::Key::Enter);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| assert_eq!(editor.photo_settings().exposure, 2.25));

        harness.get_by_role_and_label(role, "Exposure").click();
        harness.step();
        assert!(harness.ctx.text_edit_focused());
        harness.event(egui::Event::Text("3".into()));
        harness.step();
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| {
            assert_eq!(
                editor.photo_settings().exposure,
                2.25,
                "Escape discards the draft"
            )
        });
    });
}

#[test]
fn native_file_menu_keeps_unavailable_commands_discoverable() {
    editor_harness(|mut harness, _| {
        harness.try_run_realtime().unwrap();
        let state = harness.read(|editor| editor.application_menu_state());
        assert!(state.enabled(Action::AddScans), "Add Scans stays reachable");
        assert!(
            !state.enabled(Action::Export),
            "Export stays listed but unavailable without photos"
        );
        assert_eq!(state.label(Action::AddScans), "Add Scans…");
        assert_eq!(state.label(Action::Export), "Export…");
    });
}
