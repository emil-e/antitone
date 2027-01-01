use super::*;

fn frame(
    editor: &mut impl UiFixture,
    context: &egui::Context,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    editor.before_frame();
    context.enable_accesskit();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| editor.ui(ui));
        },
    );
    output.textures_delta.clear();
    output
}

fn labels(
    editor: &mut impl UiFixture,
    context: &egui::Context,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    ui_labels(frame(editor, context, size, events))
}

fn accessible_value_rect(output: &egui::FullOutput, value: &str) -> egui::Rect {
    let bounds = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.value() == Some(value))
        .and_then(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("missing accessibility value {value:?}"));
    egui::Rect::from_min_max(
        egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
        egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
    )
}

fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

fn key(key: egui::Key) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]
}

fn click(editor: &mut impl UiFixture, context: &egui::Context, size: egui::Vec2, pos: egui::Pos2) {
    for pressed in [true, false] {
        frame(editor, context, size, pointer(pos, pressed));
    }
}

fn warm(editor: &mut impl UiFixture, context: &egui::Context, size: egui::Vec2) {
    for _ in 0..4 {
        frame(editor, context, size, vec![]);
    }
}

#[test]
fn painted_label_bounds_include_right_aligned_galley_offsets() {
    let context = egui::Context::default();
    let mut bounds = egui::Rect::NOTHING;
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800., 600.),
            )),
            ..Default::default()
        },
        |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                bounds = ui.label("Trailing state").rect;
            });
        },
    );
    output.textures_delta.clear();
    let text = ui_labels(output)
        .into_iter()
        .find(|(s, _)| s == "Trailing state")
        .unwrap()
        .1;
    // Text painting snaps its origin to physical pixels.
    assert!(
        bounds.expand(0.5).contains_rect(text),
        "{text:?} outside {bounds:?}"
    );
}

#[test]
fn bar_and_canvas_are_stable_across_tools_source_quality_loading_and_errors() {
    for size in [egui::vec2(1100., 800.), egui::vec2(800., 600.)] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        let context = egui::Context::default();
        warm(&mut editor, &context, size);
        let canvas = editor.canvas_layout().unwrap().0.canvas;
        let bar = egui::containers::panel::PanelState::load(&context, egui::Id::new("viewer-bar"))
            .unwrap()
            .outer_rect;
        assert_eq!(bar.height(), 40.);
        let before = labels(&mut editor, &context, size, vec![]);
        let mode_switch = before.iter().find(|(s, _)| s == "Lightbox").unwrap().1;
        let fit = before.iter().find(|(s, _)| s == "Fit").unwrap().1;
        assert!(fit.top() >= canvas.bottom());
        assert!(mode_switch.right() <= fit.left());
        let mut tool_fit = None;
        for kind in [PickerCase::Dmin, PickerCase::Gamma, PickerCase::Wb] {
            editor.preview_picker(kind);
            warm(&mut editor, &context, size);
            assert_eq!(editor.canvas_layout().unwrap().0.canvas, canvas, "{kind:?}");
            let tool_labels = labels(&mut editor, &context, size, vec![]);
            assert!(!tool_labels.iter().any(|(s, _)| s == "Lightbox"));
            let current = tool_labels.iter().find(|(s, _)| s == "Fit").unwrap().1;
            // Without the mode switch, the tool control moves left but keeps its hit target.
            assert!(current.left() <= mode_switch.left());
            assert_eq!(current.top(), fit.top());
            assert_eq!(current.size(), fit.size());
            assert_eq!(current, *tool_fit.get_or_insert(current));
            editor.finish_pick(&crate::application::UiContext::render_only());
        }
        crate::application::test_support::with_application(editor, |app| {
            app.update(flat_fixture);
            warm(app, &context, size);
            assert_eq!(
                app.read(|editor| editor.canvas_layout().unwrap().0.canvas),
                canvas
            );
            assert_eq!(
                labels(app, &context, size, vec![])
                    .iter()
                    .find(|(label, _)| label == "Fit")
                    .unwrap()
                    .1,
                tool_fit.unwrap()
            );
            app.update(|editor| {
                editor.end_tool();
                editor.begin_crop();
            });
            warm(app, &context, size);
            assert_eq!(
                app.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap().canvas),
                canvas
            );
            app.update(|editor| {
                editor.hosted_action(tool::Action::Dismiss);
                editor.document.view().set_source(true);
                editor.document.view().set_source_exposure(12.3);
                editor
                    .status
                    .set("Rejected measurement; accepted processing unchanged");
            });
            warm(app, &context, size);
            assert_eq!(
                app.read(|editor| editor.canvas_layout().unwrap().0.canvas),
                canvas
            );
            app.update(|editor| {
                editor.document.view().take_loaded();
                editor.set_test_busy(true);
            });
            let busy = labels(app, &context, size, vec![]);
            assert_eq!(busy.iter().find(|(s, _)| s == "Fit").unwrap().1, fit);
            app.update(|editor| editor.set_test_busy(false));
            let empty = labels(app, &context, size, vec![]);
            assert_eq!(empty.iter().find(|(s, _)| s == "Fit").unwrap().1, fit);
        });
    }
}

#[test]
fn picker_uses_current_composition_and_navigation_without_a_private_view() {
    for source in [false, true] {
        let mut editor = authored_fixture(&["patches.dng"]);
        editor = accepted_input(editor, InputSettings::Digital {});
        let area = editor.document.view().loaded().unwrap().area();
        editor.photo_orientation_mut().turn_clockwise();
        editor.photo_orientation_mut().flip_horizontal = true;
        *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
            x: area.x + 20,
            y: area.y + 10,
            width: area.width - 40,
            height: area.height - 20,
        }));
        editor.document.view().set_source(source);
        let project = editor.document.accepted().project.clone();
        let canvas = egui::Rect::from_min_size(egui::pos2(20., 30.), egui::vec2(800., 600.));
        let normal = editor.document.view().framing(area).unwrap();
        let mut viewport = editor.document.view().viewport();
        let fit = viewport.layout_composition(canvas, normal, 2.);
        viewport.zoom_at(fit, 2., 2., canvas.center());
        let previous = viewport.layout_composition(canvas, normal, 2.);
        editor.document.view().set_viewport(viewport);
        editor.document.viewer.visit.canvas_frame.layout = Some((previous, 2.));
        let anchor = previous.source_point(canvas.center());
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.preview_picker(PickerCase::Wb);
                assert!(editor.picking());
                assert_eq!(editor.document.view().showing_source(), source);
                assert_eq!(editor.document.view().viewport(), viewport);
                let layout = paint_picker(editor, canvas, cx);
                assert_eq!(layout.composition, normal);
                assert_eq!(layout.scale, previous.scale);
                assert!((layout.source_point(canvas.center()) - anchor).length() < 0.002);

                editor.document.view().viewport_mut().zoom = Some(2.25);
                editor.document.view().set_source(!source);
                let layout = paint_picker(editor, canvas, cx);
                assert_eq!(layout.scale, 2.25 / 2.);
                assert_eq!(layout.composition, normal);
                let navigated = editor.document.view().viewport();
                editor.preview_picker(PickerCase::Gamma);
                assert!(editor.picking());
                assert_eq!(editor.document.view().viewport(), navigated);
                assert_eq!(editor.document.view().showing_source(), !source);
                editor.end_tool();
                assert!(!editor.picking());
                assert_eq!(editor.document.view().showing_source(), !source);
                assert_eq!(editor.document.view().viewport(), navigated);
                assert_eq!(editor.document.accepted().project, project);
            })
        });
    }
}

#[test]
fn picker_identity_and_actions_fit_the_drawer_outside_the_owning_tab() {
    let size = egui::vec2(700., 600.);
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let context = egui::Context::default();
    editor.inspector_tab = crate::editor::ui::InspectorTab::Rendering;
    editor.preview_picker(PickerCase::FilmWb);
    warm(&mut editor, &context, size);
    let output = frame(&mut editor, &context, size, vec![]);
    assert_tool_actions_fit(&output, &context, "Active tool: Film WB neutral");
}

fn assert_tool_actions_fit(output: &egui::FullOutput, context: &egui::Context, identity: &str) {
    let inspector = egui::containers::panel::PanelState::load(context, egui::Id::new("controls"))
        .unwrap()
        .outer_rect;
    let identity = accessible_value_rect(output, identity);
    let button = |name| {
        let update = output.platform_output.accesskit_update.as_ref().unwrap();
        let (_, node) = update
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::accesskit::Role::Button && node.label() == Some(name)
            })
            .unwrap();
        let bounds = node.bounds().unwrap();
        egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        )
    };
    let cancel = button("Cancel");
    let apply = button("Apply");
    for region in [identity, cancel, apply] {
        assert!(
            region.is_positive() && inspector.contains_rect(region),
            "{region:?} outside {inspector:?}"
        );
    }
    assert!(identity.right() <= cancel.left() && cancel.right() <= apply.left());
}

#[test]
fn viewer_help_shows_platform_shortcuts_and_filmstrip_gestures() {
    use egui::os::OperatingSystem;

    for (size, os, key_labels) in [
        (
            egui::vec2(1100., 800.),
            OperatingSystem::Mac,
            &[("Cmd", "Shift", "Shift+Cmd+A"), ("⌘", "⇧", "⇧⌘A")][..],
        ),
        (
            egui::vec2(800., 600.),
            OperatingSystem::Windows,
            &[("Ctrl", "Shift", "Ctrl+Shift+A")][..],
        ),
    ] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        let context = egui::Context::default();
        context.set_os(os);
        warm(&mut editor, &context, size);
        let before = editor.document.accepted().project.clone();
        let text = labels(&mut editor, &context, size, vec![]);
        let help = text
            .iter()
            .find(|(s, _)| s == "Viewer help")
            .unwrap()
            .1
            .center();
        click(&mut editor, &context, size, help);
        let text = labels(&mut editor, &context, size, vec![]);
        let visible = |instruction: &str| {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            text.iter()
                .any(|(s, bounds)| s == instruction && screen.contains_rect(*bounds))
        };
        assert!(visible("Z: Fit / 100% · F: Fullscreen"));
        assert!(visible("Filmstrip selection"));
        assert!(
            key_labels.iter().any(|(toggle, range, active)| {
                visible(&format!(
                    "{toggle}-click toggles selection · {range}-click selects a range"
                )) && visible(&format!("{active}: select active photo only"))
            }),
            "missing visible selection help for {os:?}: {text:?}"
        );
        frame(&mut editor, &context, size, key(egui::Key::Escape));
        assert!(!egui::Popup::is_any_open(&context));
        assert_eq!(editor.document.accepted().project, before);
    }
}

#[test]
fn zoom_shortcut_uses_framing_not_zoom_history_and_ignores_key_repeat() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let context = egui::Context::default();
    let size = egui::vec2(1100., 800.);
    warm(&mut editor, &context, size);
    let (fitted, density) = editor.canvas_layout().unwrap();
    let explicit_zoom = fitted.scale * density;
    assert_ne!(explicit_zoom, 1.);
    editor.document.view().viewport_mut().zoom = Some(explicit_zoom);
    frame(&mut editor, &context, size, vec![]);
    assert_eq!(editor.canvas_layout().unwrap().0.image, fitted.image);

    frame(&mut editor, &context, size, key(egui::Key::Z));
    assert_eq!(editor.document.view().viewport().zoom, Some(1.));
    frame(&mut editor, &context, size, key(egui::Key::Z));
    assert_eq!(editor.document.view().viewport().zoom, Some(1.));
    frame(
        &mut editor,
        &context,
        size,
        vec![egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );

    editor.document.view().viewport_mut().zoom = Some(2.);
    frame(&mut editor, &context, size, key(egui::Key::Z));
    assert_eq!(editor.canvas_layout().unwrap().0.image, fitted.image);
    assert!(editor.document.view().viewport().zoom.is_none());
}

#[test]
fn bar_inspector_and_help_own_pointer_drag_wheel_and_escape_before_the_canvas() {
    let size = egui::vec2(800., 600.);
    for cropping in [false, true] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        let context = egui::Context::default();
        if cropping {
            editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
            editor.scopes.visible = false;
            editor.begin_crop();
        } else {
            editor.preview_picker(PickerCase::Wb);
        }
        editor.document.view().viewport_mut().zoom = Some(2.);
        warm(&mut editor, &context, size);
        let viewport = editor.document.view().viewport();
        let draft = editor.document.crop_edit().map(|edit| edit.draft);
        let region = editor.test_pick_region();
        let output = frame(&mut editor, &context, size, vec![]);
        let picker_identity =
            (!cropping).then(|| accessible_value_rect(&output, "Active tool: WB neutral"));
        let text = ui_labels(output);
        let identity = picker_identity.unwrap_or_else(|| {
            text.iter()
                .find(|(s, _)| s == "Crop & straighten")
                .unwrap()
                .1
        });
        let title = identity.center();
        frame(&mut editor, &context, size, pointer(title, true));
        frame(
            &mut editor,
            &context,
            size,
            vec![egui::Event::PointerMoved(title + egui::vec2(-100., -100.))],
        );
        frame(
            &mut editor,
            &context,
            size,
            pointer(title + egui::vec2(-100., -100.), false),
        );
        assert_eq!(editor.document.view().viewport(), viewport);
        assert_eq!(editor.test_pick_region(), region);
        assert_eq!(editor.document.crop_edit().map(|edit| edit.draft), draft);
        let help = text.iter().find(|(s, _)| s == "Viewer help").unwrap().1;
        assert!(
            !help.intersects(identity),
            "help {help:?} overlaps {identity:?}"
        );
        click(&mut editor, &context, size, help.center());
        assert!(
            egui::Popup::is_any_open(&context),
            "cropping={cropping}, help={help:?}, error={:?}",
            editor.document.view().preview().working.error()
        );
        let canvas = editor
            .document
            .crop_edit()
            .and_then(|edit| edit.layout)
            .or(editor.canvas_layout().map(|(layout, _)| layout))
            .unwrap()
            .canvas;
        frame(
            &mut editor,
            &context,
            size,
            vec![
                egui::Event::PointerMoved(canvas.center()),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    delta: egui::vec2(0., -80.),
                    modifiers: egui::Modifiers::COMMAND,
                },
            ],
        );
        assert_eq!(editor.document.view().viewport(), viewport);
        assert_eq!(editor.test_pick_region(), region);
        frame(&mut editor, &context, size, key(egui::Key::Escape));
        assert!(!egui::Popup::is_any_open(&context));
        assert!(editor.document.crop_edit().is_some() || editor.test_pick().is_some());
        frame(&mut editor, &context, size, key(egui::Key::Escape));
        assert!(editor.document.crop_edit().is_none() && editor.test_pick().is_none());
    }
}

#[test]
fn compact_viewer_keeps_zoom_to_actual_pixels_available_in_help() {
    let size = egui::vec2(550., 600.);
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.preview_picker(PickerCase::Wb);
    editor.document.view().set_source(true);
    editor.document.view().viewport_mut().zoom = Some(2.);
    let context = egui::Context::default();
    warm(&mut editor, &context, size);

    let text = labels(&mut editor, &context, size, vec![]);
    assert!(!text.iter().any(|(s, _)| s == "100%"));
    let help = text.iter().find(|(s, _)| s == "Viewer help").unwrap().1;
    click(&mut editor, &context, size, help.center());
    let text = labels(&mut editor, &context, size, vec![]);
    let zoom = text.iter().find(|(s, _)| s == "Zoom to 100%").unwrap().1;
    click(&mut editor, &context, size, zoom.center());
    assert_eq!(editor.document.view().viewport().zoom, Some(1.));
    assert!(editor.test_pick().is_some());
    assert!(!egui::Popup::is_any_open(&context));
}

#[test]
fn viewer_requests_a_native_rotation_cursor_and_restores_it_on_popup_and_crop_exit() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.scopes.visible = false;
    editor.begin_crop();
    let context = egui::Context::default();
    let size = egui::vec2(800., 600.);
    warm(&mut editor, &context, size);
    let layout = editor.document.crop_edit().unwrap().layout.unwrap();
    let point = layout.image.right_center() + egui::vec2(18., 0.);
    assert!(layout.canvas.contains(point));
    let output = frame(
        &mut editor,
        &context,
        size,
        vec![egui::Event::PointerMoved(point)],
    );
    let expected = ui::icons::rotation_cursor(
        &context,
        egui::Id::new("expected-rotation-cursor"),
        (point - layout.image.center()).angle() + std::f32::consts::FRAC_PI_2,
    );
    assert_eq!(
        output.platform_output.cursor_image.as_ref(),
        Some(&expected)
    );
    assert_eq!(
        output.platform_output.cursor_icon,
        egui::CursorIcon::Crosshair
    );
    let draft = editor.document.crop_edit().unwrap().draft;
    egui::Popup::open_id(&context, egui::Id::new("rotation-cursor-popup"));
    let blocked = frame(&mut editor, &context, size, vec![]);
    assert!(blocked.platform_output.cursor_image.is_none());
    assert_ne!(blocked.platform_output.cursor_icon, egui::CursorIcon::None);
    assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
    egui::Popup::close_all(&context);
    editor.hosted_action(tool::Action::Dismiss);
    let exited = frame(&mut editor, &context, size, vec![]);
    assert!(exited.platform_output.cursor_image.is_none());
    assert_ne!(exited.platform_output.cursor_icon, egui::CursorIcon::None);
    assert!(editor.document.crop_edit().is_none());
}

#[test]
fn bottom_crop_handles_are_unobstructed_without_reframing_or_docking() {
    for size in [egui::vec2(1100., 800.), egui::vec2(800., 600.)] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        let context = egui::Context::default();
        editor.begin_crop();
        warm(&mut editor, &context, size);
        let layout = editor.document.crop_edit().unwrap().layout.unwrap();
        let draft = editor.document.crop_edit().unwrap().draft;
        let viewport = editor.document.view().viewport();
        let text = labels(&mut editor, &context, size, vec![]);
        for name in ["Apply", "Cancel"] {
            assert!(
                text.iter().find(|(s, _)| s == name).unwrap().1.left() >= layout.canvas.right()
            );
        }
        assert_eq!(editor.document.view().viewport(), viewport);
        let handle = layout.image.center_bottom();
        frame(&mut editor, &context, size, pointer(handle, true));
        frame(
            &mut editor,
            &context,
            size,
            vec![egui::Event::PointerMoved(handle - egui::vec2(0., 20.))],
        );
        frame(
            &mut editor,
            &context,
            size,
            pointer(handle - egui::vec2(0., 20.), false),
        );
        assert_ne!(editor.document.crop_edit().unwrap().draft, draft);
        editor.hosted_action(tool::Action::Dismiss);
    }
}

#[test]
fn numeric_enter_and_escape_are_handled_before_picker_or_crop_shortcuts() {
    let size = egui::vec2(800., 600.);
    for cropping in [false, true] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        let context = egui::Context::default();
        if cropping {
            editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
            editor.scopes.visible = false;
            editor.begin_crop();
        } else {
            editor.preview_picker(PickerCase::Dmin);
            editor.set_test_pick_region(Some(Coverage::rectangle(Rect {
                x: 20,
                y: 30,
                width: 32,
                height: 32,
            })));
        }
        crate::application::test_support::with_application(editor, |app| {
            warm(app, &context, size);
            if !cropping {
                let text = labels(app, &context, size, vec![]);
                click(
                    app,
                    &context,
                    size,
                    text.iter()
                        .find(|(s, _)| s == "Source inspection")
                        .unwrap()
                        .1
                        .center(),
                );
            }
            let numeric = |text: &[(String, egui::Rect)]| {
                text.iter()
                    .find(|(s, _)| {
                        if cropping {
                            s.ends_with('°')
                        } else {
                            s.parse::<f64>().is_ok()
                        }
                    })
                    .unwrap_or_else(|| {
                        panic!("numeric missing: cropping={cropping} labels={text:?}")
                    })
                    .1
                    .center()
            };
            let text = labels(app, &context, size, vec![]);
            click(app, &context, size, numeric(&text));
            assert!(context.egui_wants_keyboard_input());
            frame(app, &context, size, vec![egui::Event::Text("12".into())]);
            frame(app, &context, size, key(egui::Key::Enter));
            frame(app, &context, size, vec![]);
            let accepted = app.read(|editor| {
                assert!(!editor.interaction_blocked());
                assert!(editor.document.crop_edit().is_some() || editor.test_pick().is_some());
                if cropping {
                    assert!(editor.document.crop_edit().unwrap().draft.angle.abs() > 0.1);
                } else {
                    assert_eq!(editor.document.view().viewing().exposure, 12.);
                }
                (
                    editor.test_pick_region(),
                    editor.document.crop_edit().map(|edit| edit.draft),
                    editor.document.view().viewing().exposure,
                )
            });
            let text = labels(app, &context, size, vec![]);
            click(app, &context, size, numeric(&text));
            assert!(
                context.egui_wants_keyboard_input(),
                "second numeric click: cropping={cropping} labels={text:?}"
            );
            frame(app, &context, size, vec![egui::Event::Text("5".into())]);
            assert!(
                context.egui_wants_keyboard_input(),
                "numeric text lost focus: cropping={cropping}"
            );
            assert_eq!(
                app.read(|editor| (
                    editor.test_pick_region(),
                    editor.document.crop_edit().map(|edit| edit.draft),
                    editor.document.view().viewing().exposure
                )),
                accepted,
                "pending text changed state: cropping={cropping}"
            );
            frame(app, &context, size, key(egui::Key::Escape));
            frame(app, &context, size, vec![]);
            assert_eq!(
                app.read(|editor| (
                    editor.test_pick_region(),
                    editor.document.crop_edit().map(|edit| edit.draft),
                    editor.document.view().viewing().exposure
                )),
                accepted
            );
            app.read(|editor| {
                assert!(editor.document.crop_edit().is_some() || editor.test_pick().is_some())
            });
        });
    }
}

fn flat_fixture(editor: &mut Editor) {
    let ready = editor.document.view().loaded().unwrap();
    let reference = NativePhoto {
        reference: None,
        capture: ready.capture.clone(),
        key: crate::capture::CaptureKey::new(std::path::Path::new("light.ARW"), ready.key.info())
            .into(),
    };
    crate::editor::tests::paused_reference_fixture(editor, reference, None);
}

#[test]
fn crop_numeric_cancellation_survives_hiding_and_reopening_composition() {
    let size = egui::vec2(800., 600.);
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    editor.scopes.visible = false;
    editor.begin_crop();
    let area = editor.document.view().loaded().unwrap().area();
    editor.document.crop_state().unwrap().borrow_mut().draft = Crop::from_region(area)
        .straightened(area, 0.123456789)
        .unwrap();
    let context = egui::Context::default();
    warm(&mut editor, &context, size);
    let draft = editor.document.crop_edit().unwrap().draft;
    let viewport = editor.document.view().viewport();
    let project = editor.document.accepted().project.clone();
    let text = labels(&mut editor, &context, size, vec![]);
    click(
        &mut editor,
        &context,
        size,
        text.iter()
            .find(|(s, _)| s.ends_with('°'))
            .unwrap()
            .1
            .center(),
    );
    frame(
        &mut editor,
        &context,
        size,
        vec![egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
    );
    frame(
        &mut editor,
        &context,
        size,
        vec![egui::Event::Text("23".into())],
    );
    frame(&mut editor, &context, size, key(egui::Key::Escape));
    editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion;
    warm(&mut editor, &context, size);
    let text = labels(&mut editor, &context, size, vec![]);
    click(
        &mut editor,
        &context,
        size,
        text.iter().find(|(s, _)| s == "Photo").unwrap().1.center(),
    );
    warm(&mut editor, &context, size);
    assert_eq!(editor.inspector_tab, crate::editor::ui::InspectorTab::Photo);
    assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
    assert_eq!(editor.document.view().viewport(), viewport);
    assert_eq!(editor.document.accepted().project, project);
    let text = labels(&mut editor, &context, size, vec![]);
    click(
        &mut editor,
        &context,
        size,
        text.iter()
            .find(|(s, _)| s.ends_with('°'))
            .unwrap()
            .1
            .center(),
    );
    frame(
        &mut editor,
        &context,
        size,
        vec![egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
    );
    frame(
        &mut editor,
        &context,
        size,
        vec![egui::Event::Text("8.125".into())],
    );
    frame(&mut editor, &context, size, key(egui::Key::Enter));
    let edited = editor.document.crop_edit().unwrap().draft;
    let edited_viewport = editor.document.view().viewport();
    assert_eq!(
        -edited.angle
            * Composition::new(
                area,
                editor.document.accepted().project.input.scan_orientation(),
                editor.photo_orientation()
            )
            .unwrap()
            .handedness(),
        8.125_f64.to_radians()
    );
    let text = labels(&mut editor, &context, size, vec![]);
    click(
        &mut editor,
        &context,
        size,
        text.iter()
            .find(|(s, _)| s == "Rendering")
            .unwrap()
            .1
            .center(),
    );
    warm(&mut editor, &context, size);
    assert_eq!(editor.document.crop_edit().unwrap().draft, edited);
    assert_eq!(editor.document.view().viewport(), edited_viewport);
    assert_eq!(editor.document.accepted().project, project);
}

#[test]
fn geometry_tool_actions_stay_reachable_across_tabs_without_losing_the_draft() {
    for (size, cropping, source) in [
        (egui::vec2(1100., 800.), true, false),
        (egui::vec2(700., 600.), true, true),
        (egui::vec2(800., 600.), false, false),
    ] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        editor.scopes.visible = false;
        editor.document.view().set_source(source);
        let context = egui::Context::default();
        warm(&mut editor, &context, size);
        let project = editor.document.accepted().project.clone();
        let (section, drawer, identity) = if cropping {
            ("photo-composition", "Aspect", "Active tool: Crop")
        } else {
            (
                "roll-flat-field",
                "Remeasure film base after applying.",
                "Active tool: Flat-field",
            )
        };
        editor.preferences.sections.insert(section.into(), false);
        if cropping {
            editor.begin_crop();
        } else {
            flat_fixture(&mut editor);
            let area = editor.document.view().loaded().unwrap().area();
            editor.set_test_pick_region(Some(Coverage::rectangle(Rect {
                x: area.x + 20,
                y: area.y + 30,
                width: 32,
                height: 32,
            })));
        }
        let draft = editor.document.crop_edit().map(|edit| edit.draft);
        let region = editor.test_pick_region();
        crate::application::test_support::with_application(editor, |app| {
            for tab in [
                crate::editor::ui::InspectorTab::Conversion,
                crate::editor::ui::InspectorTab::Photo,
                crate::editor::ui::InspectorTab::Rendering,
            ] {
                app.update(|editor| editor.inspector_tab = tab);
                warm(app, &context, size);
                let output = frame(app, &context, size, vec![]);
                assert_tool_actions_fit(&output, &context, identity);
                let labels = ui_labels(output.clone());
                let bounds = |label| labels.iter().find(|(name, _)| name == label).unwrap().1;
                let tabs = bounds("Conversion");
                assert!(bounds(drawer).bottom() <= tabs.top());

                if cropping {
                    use crate::editor::ui::test_support::named_rect;
                    let reset = named_rect(&output, "Reset draft");
                    let guides = named_rect(&output, "Show thirds guides");
                    let frame = output
                        .shapes
                        .iter()
                        .find_map(|clipped| match &clipped.shape {
                            egui::Shape::Rect(shape)
                                if shape.fill != egui::Color32::TRANSPARENT
                                    && shape.rect.contains_rect(reset)
                                    && shape.rect.contains_rect(guides)
                                    && shape.rect.bottom() <= tabs.top() =>
                            {
                                Some(shape.rect)
                            }
                            _ => None,
                        })
                        .expect("the drawer frame surrounds its controls");
                    let top = reset.top() - frame.top();
                    let bottom = frame.bottom() - guides.bottom();
                    assert!(
                        (top - bottom).abs() <= 0.5,
                        "Crop drawer insets: top {top}, bottom {bottom}"
                    );
                }
                app.read(|editor| {
                    assert_eq!(editor.document.crop_edit().map(|edit| edit.draft), draft);
                    assert_eq!(editor.test_pick_region(), region);
                });
            }
            let text = labels(app, &context, size, vec![]);
            click(
                app,
                &context,
                size,
                text.iter().find(|(s, _)| s == "Cancel").unwrap().1.center(),
            );
            app.read(|editor| {
                assert!(editor.document.crop_edit().is_none() && editor.test_pick().is_none());
                assert_eq!(editor.document.view().showing_source(), source);
                assert_eq!(editor.document.accepted().project, project);
                assert_eq!(editor.preferences.sections.get(section), Some(&false));
            });
        });
    }
}

#[test]
fn picker_bar_actions_preserve_cancel_and_measurement_transactions() {
    let size = egui::vec2(800., 600.);
    for pick in [PickerCase::Dmin, PickerCase::Gamma, PickerCase::Wb] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        let _hold = crate::background::testing::pause();
        crate::application::test_support::with_application(editor, |app| {
            app.update(|editor| editor.document.view().viewport_mut().zoom = Some(2.));
            let context = egui::Context::default();
            warm(app, &context, size);
            let project = app.read(|editor| editor.document.accepted().project.clone());
            let view = app.read(|editor| editor.document.view().viewport());
            app.enter(|editor, cx| editor.begin_test_picker(pick, cx));
            warm(app, &context, size);
            let output = frame(app, &context, size, vec![]);
            assert!(
                output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some("Apply"))
                    .unwrap()
                    .1
                    .is_disabled()
            );
            let text = labels(app, &context, size, vec![]);
            click(
                app,
                &context,
                size,
                text.iter().find(|(s, _)| s == "Cancel").unwrap().1.center(),
            );
            app.read(|editor| {
                assert!(editor.test_pick().is_none());
                assert_eq!(editor.document.view().viewport(), view);
                assert_eq!(editor.document.accepted().project, project);
            });
            app.enter(|editor, cx| editor.begin_test_picker(pick, cx));
            app.pump();
            app.update(|editor| {
                let area = editor.document.view().loaded().unwrap().area();
                editor.set_test_pick_region(Some(Coverage::rectangle(Rect {
                    x: area.x + 20,
                    y: area.y + 30,
                    width: 32,
                    height: 32,
                })));
            });
            warm(app, &context, size);
            let text = labels(app, &context, size, vec![]);
            click(
                app,
                &context,
                size,
                text.iter().find(|(s, _)| s == "Apply").unwrap().1.center(),
            );
            app.pump();
            app.read(|editor| {
                assert!(
                    editor.interaction_blocked(),
                    "{pick:?}: {}; pick={:?}, region={:?}",
                    editor.status,
                    editor.test_pick(),
                    editor.test_pick_region()
                );
                assert_eq!(editor.document.accepted().project, project);
                assert!(editor.test_pick().is_none());
                assert_eq!(editor.document.view().viewport(), view);
            });
            let output = frame(app, &context, size, vec![]);
            for name in ["Cancel", "Apply"] {
                assert!(
                    output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes
                        .iter()
                        .all(|(_, node)| node.label() != Some(name))
                );
            }
        });
    }
}

#[test]
fn measurement_button_and_enter_register_and_finish_without_the_post_draw_launchers() {
    use crate::application::test_support::{TestApplication, with_application};

    struct FeatureUi<'frame, 'scope>(&'frame mut TestApplication<'scope, Editor>);
    impl UiFixture for FeatureUi<'_, '_> {
        fn ui(&mut self, ui: &mut egui::Ui) {
            let cx = self.0.access();
            self.0.update(|editor| editor.draw_ui(ui, &cx));
        }
    }

    for enter in [false, true] {
        let mut editor = crate::editor::tests::with_document_services(fixture());
        add_ready_fixture(&mut editor);
        // This proxy fixture's display geometry is larger than its SDK sensor.
        // Use an eligible sensor interior, also inside the displayed source area.
        let region = Coverage::rectangle(Rect {
            x: 20,
            y: 20,
            width: 24,
            height: 24,
        });
        let source = editor.source_context().unwrap().capture;
        let expected = crate::sampling::camera::reference_coverage(
            &source,
            None,
            region,
            fixture_evaluation(),
            &fixture_gpu().1,
        )
        .unwrap();
        editor.set_dmin(Some(expected * 1.05));

        with_application(editor, |app| {
            let context = egui::Context::default();
            let size = egui::vec2(800., 600.);
            let mut feature = FeatureUi(app);
            warm(&mut feature, &context, size);
            feature
                .0
                .enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
            feature.0.pump();
            feature.0.update(|editor| {
                editor.set_test_pick_region(Some(region));
            });
            warm(&mut feature, &context, size);
            if enter {
                frame(&mut feature, &context, size, key(egui::Key::Enter));
            } else {
                let output = frame(&mut feature, &context, size, vec![]);
                let nodes = output.platform_output.accesskit_update.unwrap().nodes;
                let apply = nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == egui::accesskit::Role::Button
                            && node.label() == Some("Apply")
                    })
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                click(
                    &mut feature,
                    &context,
                    size,
                    egui::pos2(
                        ((apply.x0 + apply.x1) * 0.5) as f32,
                        ((apply.y0 + apply.y1) * 0.5) as f32,
                    ),
                );
            }
            feature.0.pump();
            feature.0.read(|editor| {
                // A tiny measurement may finish in the first host poll. Until completion,
                // input remains reserved and accepted calibration must stay unchanged.
                if editor.measurement_pending() {
                    assert!(
                        editor.interaction_blocked(),
                        "enter={enter}: {}",
                        editor.status
                    );
                    assert_eq!(editor.dmin(), Some(expected * 1.05));
                } else {
                    assert!(
                        !editor.interaction_blocked(),
                        "enter={enter}: {}",
                        editor.status
                    );
                    assert!(editor.test_pick().is_none());
                }
            });
            // Progress requires no additional paint or post-draw launch call.
            feature.0.run_until(Duration::from_secs(5), |editor| {
                !editor.interaction_blocked()
            });
            feature.0.read(|editor| {
                let actual = editor
                    .dmin()
                    .expect("completed original-camera measurement");
                assert!(
                    (actual - expected).abs().max_element() / expected.abs().max_element() < 2e-6,
                    "{}: {actual:?} != {expected:?}",
                    editor.status
                );
                assert!(editor.test_pick().is_none() && !editor.measurement_pending());
                assert!(editor.history_label(history::Direction::Undo).is_some());
            });
        });
    }
}

#[test]
fn geometry_busy_guards_and_crop_apply_use_the_original_transactions() {
    let size = egui::vec2(800., 600.);
    for cropping in [true, false] {
        let mut editor = fixture();
        add_ready_fixture(&mut editor);
        let context = egui::Context::default();
        if cropping {
            editor.begin_crop();
        } else {
            flat_fixture(&mut editor);
        }
        crate::application::test_support::with_application(editor, |app| {
            warm(app, &context, size);
            if !cropping {
                let output = frame(app, &context, size, vec![]);
                assert!(
                    output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some("Apply"))
                        .unwrap()
                        .1
                        .is_disabled()
                );
                app.update(|editor| {
                    editor.set_test_pick_region(Some(Coverage::rectangle(Rect {
                        x: 20,
                        y: 30,
                        width: 32,
                        height: 32,
                    })))
                });
            }
            let draft = app.update(|editor| {
                editor.set_test_busy(true);
                editor.document.crop_edit().map(|edit| edit.draft)
            });
            let output = frame(app, &context, size, vec![]);
            for name in ["Cancel", "Apply"] {
                assert!(
                    output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some(name))
                        .unwrap()
                        .1
                        .is_disabled()
                );
            }
            frame(app, &context, size, key(egui::Key::Escape));
            app.read(|editor| {
                assert_eq!(editor.document.crop_edit().map(|edit| edit.draft), draft)
            });
            if cropping {
                app.update(|editor| editor.set_test_busy(false));
                let text = labels(app, &context, size, vec![]);
                click(
                    app,
                    &context,
                    size,
                    text.iter().find(|(s, _)| s == "Apply").unwrap().1.center(),
                );
                app.read(|editor| {
                    assert!(editor.document.crop_edit().is_none());
                    assert!(editor.document.view().viewport().zoom.is_none());
                });
            }
        });
    }
}

#[test]
fn source_inspection_is_hidden_outside_source_view_without_losing_its_value() {
    // The readout only appears when the viewer bar has room for it, so use a normal window
    // rather than the narrow layout, which has its own coverage.
    let size = egui::vec2(1100., 800.);
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.document.view().set_source(false);
    editor.document.view().set_source_exposure(7.25);
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        warm(app, &context, size);
        let canvas = app.read(|editor| editor.canvas_layout().unwrap().0.canvas);
        let text = labels(app, &context, size, vec![]);
        assert!(
            !text
                .iter()
                .any(|(s, _)| s == "Source inspection" || s.starts_with("Source +"))
        );
        click(
            app,
            &context,
            size,
            text.iter()
                .find(|(s, _)| s == "View source")
                .unwrap()
                .1
                .center(),
        );
        let text = labels(app, &context, size, vec![]);
        assert!(text.iter().any(|(s, _)| s == "Source +7.25 EV"));
        click(
            app,
            &context,
            size,
            text.iter()
                .find(|(s, _)| s == "Source inspection")
                .unwrap()
                .1
                .center(),
        );
        assert!(egui::Popup::is_any_open(&context));
        app.update(|editor| editor.document.view().set_source(false));
        warm(app, &context, size);
        assert!(!egui::Popup::is_any_open(&context));
        assert_eq!(
            app.read(|editor| editor.document.view().viewing().exposure),
            7.25
        );
        assert_eq!(
            app.read(|editor| editor.canvas_layout().unwrap().0.canvas),
            canvas
        );

        // In a narrow window the readout is the first thing the bar gives up, with the value still
        // retained for the popup once a wider window has room for it.
        let narrow = egui::vec2(800., 600.);
        app.update(|editor| editor.document.view().set_source(true));
        warm(app, &context, narrow);
        let text = labels(app, &context, narrow, vec![]);
        assert!(
            !text.iter().any(|(s, _)| s.starts_with("Source +")),
            "the narrow bar drops the exposure readout before its actions"
        );
        assert!(
            app.read(|editor| editor.document.view().showing_source()),
            "source viewing stays active without the readout"
        );
        assert_eq!(
            app.read(|editor| editor.document.view().viewing().exposure),
            7.25
        );
    });
}

#[test]
fn uncalibrated_view_remains_source_only_with_the_positive_toggle_disabled() {
    let mut editor = fixture();
    editor.set_dmin(None);
    editor.document.view().set_source(false);
    add_ready_fixture(&mut editor);
    let context = egui::Context::default();
    let size = egui::vec2(800., 600.);
    warm(&mut editor, &context, size);
    assert!(editor.document.view().showing_source());
    assert!(editor.canvas_layout().is_some());
    let output = frame(&mut editor, &context, size, vec![]);
    let nodes = output.platform_output.accesskit_update.unwrap().nodes;
    assert!(
        nodes
            .iter()
            .find(|(_, node)| node.label() == Some("View source"))
            .unwrap()
            .1
            .is_disabled()
    );
    assert!(editor.calibration().is_none());
}

#[test]
fn photo_toolbar_keeps_replacement_tools_available_during_a_crop() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    editor.begin_crop();
    let context = egui::Context::default();
    let size = egui::vec2(1100., 800.);
    warm(&mut editor, &context, size);
    let output = frame(&mut editor, &context, size, vec![]);
    let nodes = output.platform_output.accesskit_update.unwrap().nodes;
    for name in [
        "Turn left",
        "Turn right",
        "Flip horizontal",
        "Flip vertical",
    ] {
        assert!(
            nodes
                .iter()
                .find(|(_, node)| node.label() == Some(name))
                .unwrap()
                .1
                .is_disabled()
        );
    }
    let crop = &nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Crop & straighten"))
        .unwrap()
        .1;
    assert!(!crop.is_disabled());
    assert!(
        !nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Repair"))
            .unwrap()
            .1
            .is_disabled()
    );
    assert_eq!(crop.is_selected(), Some(true));
}

#[test]
fn pick_apply_requires_selection_and_escape_cancels_the_measurement_activity() {
    let size = egui::vec2(800., 600.);
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let _hold = crate::background::testing::pause();
    crate::application::test_support::with_application(editor, |app| {
        let context = egui::Context::default();
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Gamma, cx));
        warm(app, &context, size);
        let output = frame(app, &context, size, vec![]);
        let apply = output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some("Apply"))
            .unwrap()
            .1;
        assert!(apply.is_disabled());
        frame(app, &context, size, key(egui::Key::Enter));
        assert!(!app.read(|editor| editor.interaction_blocked()));
        app.update(|editor| {
            editor.set_test_pick_region(Some(Coverage::rectangle(Rect {
                x: 20,
                y: 30,
                width: 32,
                height: 32,
            })))
        });
        frame(app, &context, size, key(egui::Key::Enter));
        app.pump();
        app.read(|editor| {
            assert!(editor.interaction_blocked());
            assert!(!editor.has_hosted_tool());
        });
        app.update(|editor| editor.activities.elapse(Duration::from_secs(1)));
        // Let the newly opened modal complete egui's sizing pass before control discovery.
        frame(app, &context, size, vec![]);
        let output = frame(app, &context, size, vec![]);
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        for name in ["Cancel", "Apply"] {
            assert!(nodes.iter().all(|(_, node)| node.label() != Some(name)));
        }
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Cancel measurement") && !node.is_disabled())
        );
        frame(app, &context, size, key(egui::Key::Escape));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.measurement_pending()
        });
        app.read(|editor| {
            assert!(!editor.interaction_blocked());
            assert!(!editor.has_hosted_tool());
        });
    });
}
