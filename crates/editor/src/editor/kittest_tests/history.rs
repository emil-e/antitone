use super::workflow::enter_numeric;
use super::*;

#[test]
fn history_preserves_the_current_viewer_button_choice_at_both_layouts() {
    for narrow in [false, true] {
        setup(|mut h| {
            if narrow {
                set_layout(&mut h, egui::vec2(800., 600.), 270.);
            }
            let before = h.read(|editor| editor.document.accepted().project.clone());
            enter_numeric(&mut h, "Exposure", "1.25");
            let after = h.read(|editor| {
                assert_eq!(editor.photo_settings().exposure, 1.25);
                editor.document.accepted().project.clone()
            });
            assert_ne!(before, after);

            for (redo, source) in [(false, true), (true, false), (false, false), (true, true)] {
                if h.read(|editor| editor.document.viewer.showing_source()) != source {
                    h.get_by_label("View source").click();
                    h.step();
                }
                h.read(|editor| assert_eq!(editor.document.viewer.showing_source(), source));
                shortcut(&mut h, redo);
                h.read(|editor| {
                    assert_eq!(
                        &editor.document.accepted().project,
                        if redo { &after } else { &before }
                    );
                    assert_eq!(
                        editor.document.viewer.showing_source(),
                        source,
                        "history must not choose the viewer mode"
                    );
                });
                wait_for(&mut h, |editor| {
                    let working = &editor.document.viewer.preview().working;
                    working.support_ready()
                        && working
                            .displayed
                            .as_ref()
                            .is_some_and(|view| view.capture().is_inspection() == source)
                });
                h.render().unwrap();
                h.read(|editor| {
                    assert_eq!(
                        editor
                            .canvas_frame
                            .displayed
                            .as_ref()
                            .unwrap()
                            .view()
                            .capture()
                            .is_inspection(),
                        source,
                    )
                });
            }
        });
    }
}

#[test]
fn undo_waits_for_the_next_paint_instead_of_preparing_the_obsolete_grade() {
    setup(|mut h| {
        let original = h.read(|editor| editor.document.viewer.photograph().unwrap());
        enter_numeric(&mut h, "Exposure", "1.25");
        h.update(|editor| {
            let mut preview = editor.document.viewer.preview_mut();
            preview.clear();
            preview.working.proxy_only = true;
        });
        h.step();
        h.enter(|editor, cx| {
            let edited = editor.document.viewer.photograph().unwrap();
            assert_ne!(edited, original);
            {
                let working = &mut editor.document.viewer.preview_mut().working;
                assert_eq!(
                    working.capture().unwrap().recipe().unwrap().as_ref(),
                    &edited
                );
                assert!(!working.preparing() && !working.support_ready());
                working.proxy_only = false;
            }

            editor.restore_history(crate::editor::history::Direction::Undo, cx);
            assert_eq!(editor.document.viewer.photograph().unwrap(), original);
            assert!(
                !editor.document.viewer.preview().working.preparing(),
                "Undo must not dispatch the obsolete exposure before the next paint"
            );
        });
        h.step();
        super::workflow::wait_settled(&mut h);
        h.read(|editor| {
            let shown = editor.canvas_frame.displayed.as_ref().unwrap().view();
            assert_eq!(shown.capture().recipe().unwrap().as_ref(), &original);
        });
    });
}

#[test]
fn numeric_text_is_private_and_tool_start_preserves_other_accepted_values() {
    for complete in [false, true] {
        setup(|mut h| {
            let original = h.read(|editor| editor.document.accepted().project.clone());
            let source = h.read(|editor| editor.document.viewer.id().unwrap());
            let number = egui::accesskit::Role::SpinButton;
            h.get_by_role_and_label(number, "Exposure").scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(number, "Exposure").click();
            h.step();
            h.event(egui::Event::Text("1.25".into()));
            h.step();
            h.read(|editor| {
                assert_eq!(editor.document.accepted().project, original);
                assert_eq!(
                    editor.photo_settings().exposure,
                    0.,
                    "numeric text is private until completion"
                );
            });
            if complete {
                h.key_press(egui::Key::Enter);
                h.step();
                h.read(|editor| assert_eq!(editor.photo_settings().exposure, 1.25));
            }
            h.get_by_label("Crop & straighten").scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_label("Crop & straighten").click();
            h.try_run_realtime().unwrap();
            let accepted = h.read(|editor| {
                assert!(editor.document.crop_edit().is_some(), "{}", editor.status);
                let mut expected = original.clone();
                let exposure = editor.photo_settings().exposure;
                assert_eq!(exposure, if complete { 1.25 } else { 0. });
                let layers = expected
                    .source_mut(source)
                    .unwrap()
                    .adjustment_layers
                    .as_mut()
                    .unwrap();
                layers
                    .edit(layers.records()[0].id, |layer| {
                        layer.grade.exposure = exposure
                    })
                    .unwrap();
                assert_eq!(
                    editor.document.accepted().project,
                    expected,
                    "no unrelated state changes on tool activation"
                );
                editor.document.accepted().project.clone()
            });
            h.get_by_label("Cancel").click();
            h.try_run_realtime().unwrap();
            h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
            if accepted != original {
                shortcut(&mut h, false);
                h.read(|editor| assert_eq!(editor.document.accepted().project, original));
            }
        });
    }
}

#[test]
fn a_wheel_updates_from_a_completed_numeric_baseline_with_separate_undo() {
    setup(|mut h| {
        let original = h.read(|editor| editor.document.accepted().project.clone());
        enter_numeric(&mut h, "Warmth", "0.25");
        let first_accepted = h.read(|editor| {
            assert_eq!(
                editor.photo_settings().wb,
                Balance {
                    warmth: 0.25,
                    tint: 0.
                }
            );
            editor.document.accepted().project.clone()
        });
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Warmth")
            .click();
        h.step();
        h.event(egui::Event::Text("-0.75".into()));
        h.step();
        h.get_by_label("White balance wheel").scroll_to_me();
        h.try_run_realtime().unwrap();
        assert!(h.ctx.text_edit_focused());
        let start = h.get_by_label("White balance wheel").rect().center();
        let end = start + egui::vec2(12., -7.);
        h.input_mut().events.extend([
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerMoved(end),
        ]);
        h.step();
        h.step();
        assert!(!h.ctx.text_edit_focused());
        let preview = h.read(|editor| {
            assert_eq!(editor.document.accepted().project, first_accepted);
            assert!(editor.editing());
            assert_ne!(
                editor.photo_settings().wb,
                Balance {
                    warmth: 0.25,
                    tint: 0.
                },
                "the wheel must actually preview a change"
            );
            editor.document.project_snapshot()
        });
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.read(|editor| {
            assert!(!editor.editing());
            assert_eq!(editor.document.accepted().project, preview);
            assert_ne!(preview, first_accepted);
        });
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, first_accepted));
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
    });
}

#[test]
fn dragging_a_numeric_value_keeps_one_edit_and_one_undo_through_a_pause() {
    setup(|mut h| {
        let original = h.read(|editor| editor.document.accepted().project.clone());
        let numeric = egui::accesskit::Role::SpinButton;
        h.get_by_role_and_label(numeric, "Exposure").scroll_to_me();
        h.try_run_realtime().unwrap();
        let start = h.get_by_role_and_label(numeric, "Exposure").rect().center();
        h.event(egui::Event::PointerMoved(start));
        h.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        let middle = start + egui::vec2(18., 0.);
        h.event(egui::Event::PointerMoved(middle));
        h.step();
        let preview = h.read(|editor| {
            assert_ne!(
                editor.photo_settings().exposure,
                0.,
                "the numeric drag actually changes the preview"
            );
            assert_eq!(editor.document.accepted().project, original);
            assert!(editor.editing());
            assert!(!editor.document_command_available());
            editor.photo_settings().exposure
        });
        let held = h.read(|editor| editor.document.project_snapshot());
        for _ in 0..3 {
            h.step();
        }
        h.read(|editor| {
            assert_eq!(editor.photo_settings().exposure, preview);
            assert_eq!(editor.document.accepted().project, original);
            assert_eq!(editor.document.project_snapshot(), held);
            assert!(editor.editing(), "the drag survives a stationary pointer");
        });
        let end = middle + egui::vec2(12., 0.);
        h.event(egui::Event::PointerMoved(end));
        h.step();
        let preview = h.read(|editor| {
            assert!(editor.photo_settings().exposure > preview);
            assert_eq!(editor.document.accepted().project, original);
            editor.photo_settings().exposure
        });
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        let accepted = h.read(|editor| {
            assert_eq!(editor.photo_settings().exposure, preview);
            assert!(!editor.editing(), "release leaves no mutation authority");
            assert!(editor.document_command_available());
            editor.document.accepted().project.clone()
        });
        assert_ne!(accepted, original);
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        shortcut(&mut h, true);
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
    });
}

#[test]
fn a_precision_track_preserves_a_completed_numeric_baseline_and_has_its_own_undo() {
    setup(|mut h| {
        let original = h.read(|editor| editor.document.accepted().project.clone());
        enter_numeric(&mut h, "Exposure", "1.25");
        let first_accepted = h.read(|editor| {
            assert_eq!(editor.photo_settings().exposure, 1.25);
            editor.document.accepted().project.clone()
        });
        let track = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
            .rect();
        let start = track.center();
        h.event(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
        h.event(egui::Event::PointerMoved(start));
        h.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::SHIFT,
        });
        h.step();
        h.read(|editor| {
            assert_eq!(
                editor.photo_settings().exposure,
                1.25,
                "a precision press holds the baseline"
            )
        });
        let end = start + egui::vec2(20., 0.);
        h.event(egui::Event::PointerMoved(end));
        h.step();
        let preview = h.read(|editor| {
            assert!(
                editor.photo_settings().exposure > 1.25,
                "rightward fine travel increases the baseline"
            );
            assert_eq!(editor.document.accepted().project, first_accepted);
            assert!(editor.editing());
            editor.document.project_snapshot()
        });
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        h.step();
        h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        h.step();
        h.read(|editor| assert_eq!(editor.document.accepted().project, preview));
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, first_accepted));
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
    });
}

#[test]
fn tab_and_enter_commit_document_fields_with_independent_undo_in_both_paint_orders() {
    for (first, text, second, next) in [
        ("Gamma", "1.1", "Exposure", "0.75"),
        ("Exposure", "0.75", "Gamma", "1.1"),
    ] {
        setup(|mut h| {
            stage(&mut h, "Conversion");
            let role = egui::accesskit::Role::SpinButton;
            if h.query_by_role_and_label(role, "Exposure").is_none() {
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Exposure")
                    .scroll_to_me();
                h.try_run_realtime().unwrap();
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Exposure")
                    .click();
                h.try_run_realtime().unwrap();
            }
            let original = h.read(|editor| editor.document.accepted().project.clone());
            h.get_by_role_and_label(role, first).scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(role, first).click();
            h.step();
            h.event(egui::Event::Text(text.into()));
            h.step();
            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
            h.key_press(egui::Key::Tab);
            h.step();
            h.get_by_role_and_label(role, second).scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(role, second).click();
            h.step();
            wait_for(&mut h, |e| !e.document.gamma_pivot.calculating());
            let first_accepted = h.read(|editor| {
                let project = &editor.document.accepted().project;
                if first == "Gamma" {
                    assert_eq!(project.input.gamma(), 1.1);
                    assert_eq!(
                        project.input.film_baseline().exposure,
                        original.input.film_baseline().exposure
                    );
                } else {
                    let mut expected = original.input.clone();
                    expected.film_baseline_mut().unwrap().exposure = 0.75;
                    assert_eq!(project.input, expected);
                }
                assert_eq!(project.sources, original.sources);
                project.clone()
            });
            h.event(egui::Event::Text(next.into()));
            h.step();
            h.read(|editor| assert_eq!(editor.document.accepted().project, first_accepted));
            h.key_press(egui::Key::Enter);
            h.step();
            wait_for(&mut h, |e| !e.document.gamma_pivot.calculating());
            h.read(|editor| {
                let project = &editor.document.accepted().project;
                assert_eq!(project.input.gamma(), 1.1, "{}", editor.status);
                assert_eq!(project.input.film_baseline().exposure, 0.75);
                assert_eq!(project.sources, original.sources);
            });
            shortcut(&mut h, false);
            h.read(|editor| assert_eq!(editor.document.accepted().project, first_accepted));
            shortcut(&mut h, false);
            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        });
    }
}

#[test]
fn clicking_another_number_discards_the_first_fields_text_in_both_paint_orders() {
    for (first, text, second, next) in [
        ("Exposure", "1.25", "Contrast", "1.4"),
        ("Contrast", "1.4", "Exposure", "1.25"),
    ] {
        setup(|mut h| {
            let original = h.read(|editor| editor.document.accepted().project.clone());
            let role = egui::accesskit::Role::SpinButton;
            h.get_by_role_and_label(role, first).scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(role, first).click();
            h.step();
            h.event(egui::Event::Text(text.into()));
            h.step();
            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
            h.get_by_role_and_label(role, second).scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(role, second).click();
            h.step();
            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
            h.event(egui::Event::Text(next.into()));
            h.step();
            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
            h.key_press(egui::Key::Enter);
            h.step();
            h.read(|editor| {
                let grade = editor.photo_settings();
                let expected = if second == "Exposure" {
                    (1.25, 1.)
                } else {
                    (0., 1.4)
                };
                assert_eq!((grade.exposure, grade.tone.contrast), expected);
            });
            shortcut(&mut h, false);
            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        });
    }
}

#[test]
fn pressing_another_track_discards_text_and_only_commits_the_slider_in_both_paint_orders() {
    for (field, text, track) in [
        ("Exposure", "1.25", "Contrast"),
        ("Contrast", "1.4", "Exposure"),
    ] {
        setup(|mut h| {
            let original = h.read(|editor| editor.document.accepted().project.clone());
            let spin = egui::accesskit::Role::SpinButton;
            let slider = egui::accesskit::Role::Slider;
            h.get_by_role_and_label(spin, field).scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(spin, field).click();
            h.step();
            h.event(egui::Event::Text(text.into()));
            h.step();
            h.get_by_role_and_label(slider, track).scroll_to_me();
            h.try_run_realtime().unwrap();
            assert!(h.ctx.text_edit_focused());
            let rect = h.get_by_role_and_label(slider, track).rect();
            let point = egui::pos2(rect.left() + 0.8 * rect.width(), rect.center().y);
            h.event(egui::Event::PointerMoved(point));
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.step();
            }
            h.read(|editor| {
                let grade = editor.photo_settings();
                assert!(!editor.editing());
                if field == "Exposure" {
                    assert_eq!(grade.exposure, 0.);
                    assert_ne!(grade.tone.contrast, 1.);
                } else {
                    assert_eq!(grade.tone.contrast, 1.);
                    assert_ne!(grade.exposure, 0.);
                }
            });
            shortcut(&mut h, false);

            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        });
    }
}

#[test]
fn a_track_drag_after_numeric_completion_has_live_updates_and_separate_undo() {
    for (label, fraction) in [("Contrast", 0.8), ("Exposure", 0.8), ("Exposure", 0.5)] {
        setup(|mut h| {
            let original = h.read(|editor| editor.document.accepted().project.clone());
            let role = egui::accesskit::Role::SpinButton;
            h.get_by_role_and_label(role, "Exposure").scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(role, "Exposure").click();
            h.step();
            enter_numeric(&mut h, "Exposure", "1.25");
            let first_accepted = h.read(|editor| editor.document.accepted().project.clone());
            h.get_by_role_and_label(egui::accesskit::Role::Slider, label)
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            let track = h
                .get_by_role_and_label(egui::accesskit::Role::Slider, label)
                .rect();
            let point = egui::pos2(track.left() + track.width() * fraction, track.center().y);
            h.event(egui::Event::PointerMoved(point));
            h.event(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            let clicked = h.read(|editor| {
                assert!(editor.editing());
                assert_eq!(editor.document.accepted().project, first_accepted);
                let preview = editor.document.project_snapshot();
                assert_ne!(preview, first_accepted, "the track changes the preview");
                preview
            });
            h.event(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            h.read(|editor| {
                assert!(!editor.editing());
                assert_eq!(editor.document.accepted().project, clicked);
            });
            shortcut(&mut h, false);
            h.read(|editor| assert_eq!(editor.document.accepted().project, first_accepted));
            shortcut(&mut h, false);
            h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        });
    }
}

#[test]
fn narrow_controls_keep_grouped_undo_and_release_workspace_commands() {
    setup(|mut h| {
        set_layout(&mut h, egui::vec2(800., 600.), 270.);
        let original = h.read(|editor| editor.document.accepted().project.clone());
        enter_numeric(&mut h, "Exposure", "1.25");
        let numeric = h.read(|editor| {
            assert!(!editor.editing());
            assert!(editor.document_command_available());
            editor.document.accepted().project.clone()
        });
        h.get_by_role_and_label(egui::accesskit::Role::Slider, "Contrast")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        let track = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Contrast")
            .rect();
        let start = egui::pos2(track.left() + 0.6 * track.width(), track.center().y);
        drag(&mut h, start, start + egui::vec2(10., 0.));
        h.read(|editor| {
            assert_ne!(editor.photo_settings().tone.contrast, 1.);
            assert!(!editor.editing());
            assert!(editor.document_command_available());
        });
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, numeric));
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
    });
}

fn setup<R>(test: impl FnOnce(Harness<'_, Editor>) -> R) -> R {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut h);
        h.read(|editor| {
            assert!(
                editor.document.viewer.loaded().is_some(),
                "{}",
                editor.status
            )
        });
        h.update(|e| {
            e.set_dmin(Some(DVec3::splat(0.2)));
            e.document.viewer.set_source(false);
        });
        stage(&mut h, "Photo");
        test(h)
    })
}

fn shortcut(h: &mut Harness<'_, Editor>, redo: bool) {
    h.key_press_modifiers(
        if redo {
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::COMMAND
        },
        egui::Key::Z,
    );
    h.step();
    wait_for(h, |e| {
        !e.interaction_blocked() && !e.document.viewer.loading() && !e.correction().pending()
    });
}

fn native_action(h: &mut Harness<'_, Editor>, action: crate::platform::menu::Action) {
    h.update(|editor| host::App::menu_action(editor, action));
    h.step();
    wait_for(h, |editor| !editor.interaction_blocked());
}

#[test]
fn native_history_actions_route_to_text_first_and_then_restore_the_accepted_photo() {
    use crate::platform::menu::Action;
    setup(|mut h| {
        h.update(host::App::native_menu_installed);
        let original = h.read(|editor| editor.document.accepted().project.clone());
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .click();
        h.step();
        h.event(egui::Event::Text("1.25".into()));
        h.step();
        assert!(h.ctx.text_edit_focused());
        h.read(|editor| assert_eq!(editor.application_menu_state().label(Action::Undo), "Undo"));
        native_action(&mut h, Action::Undo);
        assert!(h.ctx.text_edit_focused());
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        h.key_press(egui::Key::Enter);
        h.try_run_realtime().unwrap();
        h.read(|editor| {
            assert_eq!(
                editor.photo_settings().exposure,
                0.,
                "native Undo must change the pending text, not merely leave the project alone"
            )
        });

        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .click();
        h.step();
        h.event(egui::Event::Text("1.5".into()));
        h.step();
        native_action(&mut h, Action::Undo);
        native_action(&mut h, Action::Redo);
        h.key_press(egui::Key::Enter);
        h.try_run_realtime().unwrap();
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 1.5));
        let accepted = h.read(|editor| editor.document.accepted().project.clone());
        h.read(|editor| {
            assert_eq!(
                editor.application_menu_state().label(Action::Undo),
                "Undo Photo settings"
            )
        });
        native_action(&mut h, Action::Undo);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        h.read(|editor| {
            assert_eq!(
                editor.application_menu_state().label(Action::Redo),
                "Redo Photo settings"
            )
        });
        native_action(&mut h, Action::Redo);
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        h.update(|editor| editor.begin_crop());
        native_action(&mut h, Action::Undo);
        h.read(|editor| assert!(editor.document.crop_edit().is_some()));
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
    });
}

#[test]
fn escape_discards_a_held_slider_even_when_the_pointer_releases_later() {
    setup(|mut h| {
        let original = h.read(|editor| editor.document.accepted().project.clone());
        enter_numeric(&mut h, "Exposure", "0.75");
        let accepted = h.read(|editor| editor.document.accepted().project.clone());
        let role = egui::accesskit::Role::Slider;
        scroll_to_control(&mut h, role, "Exposure");
        let rect = h.get_by_role_and_label(role, "Exposure").rect();
        let point = rect.center() + egui::vec2(rect.width() * 0.2, 0.);
        let button = |pressed| egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.hover_at(point);
        h.event(button(true));
        h.step();
        h.read(|editor| {
            assert!(editor.editing());
            assert_ne!(editor.photo_settings().exposure, 0.75);
            assert_eq!(editor.document.accepted().project, accepted);
        });
        h.key_press(egui::Key::Escape);
        h.step();
        h.read(|editor| {
            assert!(!editor.editing());
            assert_eq!(editor.document.project_snapshot(), accepted);
        });
        h.event(button(false));
        h.step();
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
    });
}

#[test]
fn native_history_actions_cannot_interrupt_a_held_slider_or_an_open_popup() {
    use crate::platform::menu::Action;
    setup(|mut h| {
        h.update(host::App::native_menu_installed);
        enter_numeric(&mut h, "Exposure", "0.75");
        let accepted = h.read(|editor| editor.document.accepted().project.clone());
        h.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        let rect = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
            .rect();
        let start = rect.center();
        let end = start + egui::vec2(rect.width() * 0.2, 0.);
        h.hover_at(start);
        h.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.hover_at(end);
        h.step();
        let held = h.read(|editor| editor.document.project_snapshot());
        h.read(|editor| assert_ne!(editor.photo_settings().exposure, 0.75));
        h.read(|editor| assert!(!editor.application_menu_state().enabled(Action::Undo)));
        native_action(&mut h, Action::Undo);
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.document.project_snapshot(), held);
            assert!(!editor.document.write.pending());
        });
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.read(|editor| assert_eq!(editor.document.accepted().project, held));
        native_action(&mut h, Action::Undo);
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.75));

        stage(&mut h, "Rendering");
        let role = egui::accesskit::Role::ComboBox;
        scroll_to_control(&mut h, role, "Target");
        h.get_by_role_and_label(role, "Target").click();
        h.step();
        assert!(egui::Popup::is_any_open(&h.ctx));
        let before_popup_undo = h.read(|editor| editor.document.accepted().project.clone());
        h.read(|editor| assert!(!editor.application_menu_state().enabled(Action::Undo)));
        native_action(&mut h, Action::Undo);
        assert!(egui::Popup::is_any_open(&h.ctx));
        h.read(|editor| assert_eq!(editor.document.accepted().project, before_popup_undo));
        h.read(|editor| assert!(!editor.document.write.pending()));
        h.key_press(egui::Key::Escape);
        h.step();
        native_action(&mut h, Action::Undo);
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.));
    });
}

#[test]
fn native_history_restores_accepted_creative_looks_and_shares_the_numeric_lut() {
    use crate::{
        colour_treatments::{Lut3D, LutAsset},
        platform::menu::Action,
    };
    setup(|mut h| {
        h.update(host::App::native_menu_installed);
        let mut nodes = Vec::new();
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    nodes.push([r as f32, g as f32, b as f32]);
                }
            }
        }
        let chosen = Arc::new(LutAsset::new(
            "History look".into(),
            Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap()),
        ));
        let original = h.read(|editor| editor.document.accepted().project.clone());
        h.enter(|editor, cx| {
            editor.select_treatment(treatments::Source::Loaded(chosen.clone()), cx)
        });
        wait_for(&mut h, |e| e.document.lut.pending.is_none());
        h.read(|editor| assert!(!editor.dialogs.is_open(), "{}", editor.status));
        let accepted = h.read(|editor| editor.document.accepted().project.clone());
        assert!(Arc::ptr_eq(
            accepted.rendering.lut.as_ref().unwrap().lut(),
            chosen.lut()
        ));
        h.read(|editor| {
            assert_eq!(
                editor.application_menu_state().label(Action::Undo),
                "Undo LUT"
            )
        });
        native_action(&mut h, Action::Undo);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        native_action(&mut h, Action::Redo);
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        h.read(|editor| {
            assert!(Arc::ptr_eq(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap()
                    .lut(),
                chosen.lut()
            ))
        });
        h.update(|editor| editor.clear_lut());
        h.step();
        h.read(|editor| assert!(editor.document.accepted().project.rendering.lut.is_none()));
        native_action(&mut h, Action::Undo);
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        h.render().unwrap();
    });
}

#[test]
fn history_idle_navigation_and_cancelled_input_preserve_repair_bearing_versions() {
    setup(|mut h| {
        h.update(|e| {
            let source = e.document.viewer.id().unwrap();
            let support = crate::dust_repair::RepairMask::new(
                [128, 128],
                [64, 64],
                (0..4096).map(|index| index % 2 == 0).collect(),
            )
            .unwrap();
            e.dust_repairs_mut(source)
                .insert(support, crate::dust_repair::RepairOrigin::Manual, [84, 0])
                .unwrap();
        });
        let original = h.read(|editor| editor.document.accepted().project.clone());
        let original_undo =
            h.read(|editor| editor.history_label(super::super::history::Direction::Undo));
        for _ in 0..3 {
            h.step();
        }
        stage(&mut h, "Conversion");
        stage(&mut h, "Photo");
        h.render().unwrap();
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project, original);
            assert_eq!(
                editor.history_label(super::super::history::Direction::Undo),
                original_undo
            );
        });

        h.get_by_label("Crop & straighten").click();
        h.step();
        h.read(|editor| assert!(editor.document.crop_edit().is_some()));
        for _ in 0..3 {
            h.step();
        }
        h.get_by_label("Cancel").click();
        h.step();
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .click();
        h.step();
        h.event(egui::Event::Text("2.5".into()));
        h.step();
        h.key_press(egui::Key::Escape);
        h.step();
        h.try_run_realtime().unwrap();
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
        h.read(|editor| {
            assert_eq!(
                editor.history_label(super::super::history::Direction::Undo),
                original_undo
            )
        });

        enter_numeric(&mut h, "Exposure", "0.75");
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.75));
        h.read(|editor| {
            assert_eq!(
                editor.history_label(super::super::history::Direction::Undo),
                Some("Photo settings")
            )
        });
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, original));
    });
}

#[test]
fn history_slider_drag_is_one_edit_and_redo_restores_the_exact_accepted_grade() {
    setup(|mut h| {
        let before = h.read(|editor| editor.document.accepted().project.clone());
        h.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        let rect = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
            .rect();
        let start = rect.center();
        h.hover_at(start);
        h.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        for fraction in [0.1, 0.2, 0.3] {
            h.hover_at(start + egui::vec2(rect.width() * fraction, 0.));
            h.step();
        }
        let end = start + egui::vec2(rect.width() * 0.3, 0.);
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        let after = h.read(|editor| editor.document.accepted().project.clone());
        assert_ne!(after, before);
        shortcut(&mut h, false);
        h.read(|editor| {
            assert_eq!(
                editor.document.accepted().project,
                before,
                "one undo must reverse the entire drag"
            )
        });
        shortcut(&mut h, true);
        h.read(|editor| assert_eq!(editor.document.accepted().project, after));
        h.render().unwrap();
    });
}

#[test]
fn completed_numeric_and_orientation_edits_have_independent_undo() {
    setup(|mut h| {
        let initial = h.read(|editor| editor.document.accepted().project.clone());
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .click();
        h.step();
        h.event(egui::Event::Text("1.25".into()));
        h.step();
        h.read(|editor| {
            assert_eq!(
                editor.photo_settings().exposure,
                0.,
                "text is still pending"
            )
        });
        h.key_press(egui::Key::Enter);
        h.step();
        wait_for(&mut h, |editor| !editor.editing());
        h.get_by_label("Turn right").click();
        h.step();
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 1.25));
        h.read(|editor| assert_ne!(editor.photo_orientation(), Orientation::default()));
        shortcut(&mut h, false);
        h.read(|editor| {
            assert_eq!(
                editor.photo_settings().exposure,
                1.25,
                "undo rotation must retain the committed numeric edit"
            )
        });
        h.read(|editor| assert_eq!(editor.photo_orientation(), Orientation::default()));
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, initial));
    });
}

#[test]
fn completed_numeric_edits_and_section_resets_have_independent_undo() {
    setup(|mut h| {
        enter_numeric(&mut h, "Exposure", "0.5");
        {
            h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .click();
            h.step();
            h.event(egui::Event::Text("1.25".into()));
            h.step();
            h.key_press(egui::Key::Enter);
            h.step();
            wait_for(&mut h, |editor| !editor.editing());
            let reset = h
                .get_all_by_role_and_label(egui::accesskit::Role::Button, "Reset Exposure")
                .last()
                .unwrap();
            reset.click();
            h.step();
            h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.));
            shortcut(&mut h, false);
            h.read(|editor| {
                assert_eq!(
                    editor.photo_settings().exposure,
                    1.25,
                    "reset undo must retain the preceding numeric commit"
                )
            });
            shortcut(&mut h, false);
            h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.5));
        }
    });
}

#[test]
fn history_confirmed_multi_removal_can_restore_an_empty_roll_without_resetting_its_basis() {
    setup(|mut h| {
        h.update(|editor| {
            let id = editor.document.accepted().project.sources[0].id;
            let mut fixture = editor.document.fixture();
            let source = fixture.project.source_mut(id).unwrap();
            let layers = source.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
                .unwrap();
            source
                .repairs
                .insert(
                    crate::dust_repair::RepairMask::new([100, 100], [2, 2], vec![true; 4]).unwrap(),
                    crate::dust_repair::RepairOrigin::Manual,
                    [64, 0],
                )
                .unwrap();
        });
        let before = h.read(|editor| editor.document.accepted().project.clone());
        h.get_by_label("roll-1.dng")
            .click_modifiers(egui::Modifiers::COMMAND);
        h.step();
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.key_press(egui::Key::Delete);
        h.step();
        h.read(|editor| assert!(editor.dialogs.is_open()));
        h.get_by_label("Remove photos").click();
        h.step();
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|editor| assert!(editor.document.accepted().project.sources.is_empty()));

        let removed = h.read(|editor| editor.document.accepted().project.clone());
        shortcut(&mut h, false);
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
        h.read(|editor| assert!(editor.document.viewer.loaded().is_some()));
        shortcut(&mut h, true);
        h.read(|editor| assert_eq!(editor.document.accepted().project, removed));
        h.read(|editor| assert!(editor.document.viewer.loaded().is_none()));
        h.render().unwrap();
    });
}

#[test]
fn history_numeric_commit_navigation_menu_and_crop_draft_respect_input_ownership() {
    setup(|mut h| {
        let edited_photo = h.read(|editor| editor.document.viewer.id());
        enter_numeric(&mut h, "Exposure", "7.123456789012345");
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 7.123456789012345));
        let accepted = h.read(|editor| editor.document.accepted().project.clone());
        h.get_by_label("roll-1.dng").click();
        h.step();
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|editor| assert_ne!(editor.document.viewer.id(), edited_photo));
        h.read(|editor| {
            assert_eq!(
                editor
                    .application_menu_state()
                    .label(crate::platform::menu::Action::Undo),
                "Undo Photo settings",
                "the native menu names the discarded grade"
            )
        });
        native_action(&mut h, crate::platform::menu::Action::Undo);
        h.read(|editor| assert_eq!(editor.document.viewer.id(), edited_photo));
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.));
        shortcut(&mut h, true);
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        h.get_by_label("Crop & straighten").click();
        h.step();
        let crop = h.read(|editor| editor.document.crop_state().unwrap());
        shortcut(&mut h, false);
        h.read(|editor| {
            assert!(std::rc::Rc::ptr_eq(
                &crop,
                &editor.document.crop_state().unwrap()
            ));
        });
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.));
        shortcut(&mut h, true);
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(std::rc::Rc::ptr_eq(
                &crop,
                &editor.document.crop_state().unwrap()
            ));
        });
        h.get_by_label("Cancel").click();
        h.step();
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .click();
        h.step();
        h.event(egui::Event::Text("2.5".into()));
        h.step();
        shortcut(&mut h, false);
        h.read(|editor| assert!(!editor.document.write.pending(), "numeric text owns Cmd-Z"));
        h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        h.render().unwrap();
    });
}
