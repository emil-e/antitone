use super::*;

#[test]
fn branded_header_preserves_menu_availability_and_processing_state() {
    for scale in [1., 2.] {
        for width in [720., 1100.] {
            for busy in [false, true] {
                let mut editor = fixture();
                editor.set_test_busy(busy);
                let before = (
                    editor.document.accepted().project.input.film_baseline(),
                    editor.photo_settings(),
                    editor.document.dirty(),
                );
                let context = egui::Context::default();
                context.enable_accesskit();
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 600.),
                    )),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let mut output = context.run_ui(input, |ui| {
                    crate::editor::tests::paint_controller(&mut editor, ui)
                });
                assert_eq!(context.pixels_per_point(), scale);
                output.textures_delta.clear();
                let nodes = &output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes;
                let mark = &nodes
                    .iter()
                    .find(|(_, node)| node.value() == Some("Antitone"))
                    .unwrap()
                    .1;
                let bounds = mark.bounds().unwrap();

                assert!(bounds.width() > 0. && bounds.height() > 0.);
                assert!(bounds.x0 >= 0. && bounds.x1 <= f64::from(width));
                assert!(bounds.y0 >= 0. && bounds.y1 <= 600.);

                let availability = editor.application_menu_state();
                assert_eq!(
                    availability.enabled(crate::platform::menu::Action::AddScans),
                    !busy
                );
                assert!(!availability.enabled(crate::platform::menu::Action::Export));
                assert_eq!(
                    (
                        editor.document.accepted().project.input.film_baseline(),
                        editor.photo_settings(),
                        editor.document.dirty()
                    ),
                    before
                );
                assert!(editor.test_pick().is_none());
                assert!(editor.document.crop_edit().is_none());
                assert!(!editor.document.write.pending());
            }
        }
    }
}

#[test]
fn icon_tabs_have_equal_named_hit_regions_and_keep_keyboard_focus_after_selection() {
    let context = egui::Context::default();
    ui::configure_fonts(&context);
    context.enable_accesskit();
    use crate::editor::ui::InspectorTab;
    use std::cell::Cell;

    let selected = Cell::new(InspectorTab::Conversion);
    let frame = |events| {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(270., 600.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let mut tab = selected.get();
                ui::inspector_tabs(ui, &mut tab);
                selected.set(tab);
            },
        );
        output.textures_delta.clear();
        output
    };
    let first = frame(vec![]);
    let mut nodes: Vec<_> = first
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Tab)
        .collect();
    nodes.sort_by(|(_, a), (_, b)| a.bounds().unwrap().x0.total_cmp(&b.bounds().unwrap().x0));
    assert_eq!(nodes.len(), 4);
    let tab_width = nodes[0].1.bounds().unwrap().width();
    let photo_id = nodes[1].0;
    let photo_bounds = nodes[1].1.bounds().unwrap();
    let photo_center = egui::pos2(
        ((photo_bounds.x0 + photo_bounds.x1) * 0.5) as f32,
        ((photo_bounds.y0 + photo_bounds.y1) * 0.5) as f32,
    );
    let first_gap = (nodes[0].1.bounds().unwrap().x1 + nodes[1].1.bounds().unwrap().x0) * 0.5;
    let bounds = nodes[0].1.bounds().unwrap();
    let connector_gap = egui::pos2(first_gap as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
    let mut previous_right = 0.;
    for ((_, node), name) in nodes
        .into_iter()
        .zip(["Conversion", "Photo", "Project", "Rendering"])
    {
        assert_eq!(node.label(), Some(name));
        assert_eq!(node.is_selected(), Some(name == "Conversion"));

        let bounds = node.bounds().unwrap();
        assert!(bounds.height() > 0. && bounds.width() > 0.);
        assert!(bounds.x0 >= 0. && bounds.x0 >= previous_right && bounds.x1 <= 270.);
        assert!((bounds.width() - tab_width).abs() < 0.01);
        previous_right = bounds.x1;
    }

    let hovered = frame(vec![egui::Event::PointerMoved(photo_center)]);
    let highlight = hovered
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Rect(mark) if mark.rect.contains(photo_center) => Some(mark.rect),
            _ => None,
        })
        .expect("hovering Photo highlights the tab");
    let icon_bounds = hovered
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Path(outline)
                if outline.points.len() == 5
                    && highlight.contains_rect(outline.visual_bounding_rect()) =>
            {
                Some(outline.visual_bounding_rect())
            }
            _ => None,
        })
        .expect("the Photo icon outline is inside the highlight");
    assert!((icon_bounds.center().y - highlight.center().y).abs() <= 0.5);

    let key = |key| {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    };
    for pressed in [true, false] {
        frame(pointer(connector_gap, pressed));
    }
    frame(vec![egui::Event::PointerGone]);
    assert_eq!(selected.get(), InspectorTab::Conversion);

    frame(key(egui::Key::Tab));
    let focused = frame(key(egui::Key::Tab));
    assert_eq!(
        focused.platform_output.accesskit_update.unwrap().focus,
        photo_id
    );
    assert!(
        frame(vec![]).shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Photo")
        }),
        "The focused icon should show its name"
    );
    let activated = frame(key(egui::Key::Space));
    assert_eq!(
        activated.platform_output.accesskit_update.unwrap().focus,
        photo_id
    );
    assert_eq!(selected.get(), InspectorTab::Photo);
}

fn pointer(point: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(point),
        egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn successful_new_from_photo_or_rendering_selects_roll_and_opens_calibration_only() {
    for tab in [
        crate::editor::ui::InspectorTab::Photo,
        crate::editor::ui::InspectorTab::Rendering,
    ] {
        let editor = fixture();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, _| {
                editor.document.presentation.inspector_tab.set(tab);
                editor
                    .preferences
                    .sections
                    .insert("roll-calibration".into(), false);
                editor
                    .preferences
                    .sections
                    .insert("photo-white-balance".into(), false);
                editor
                    .preferences
                    .sections
                    .insert("roll-response".into(), false);
                let before = editor.preferences.clone();
                editor.new_project();
                assert_eq!(
                    editor.document.presentation.inspector_tab.get(),
                    crate::editor::ui::InspectorTab::Conversion
                );
                assert!(!editor.interaction_blocked());
                assert!(editor.preferences.sections["roll-calibration"]);
                assert!(!editor.preferences.sections["photo-white-balance"]);
                assert!(!editor.preferences.sections["roll-response"]);
                assert_eq!(editor.preferences.filmstrip_height, before.filmstrip_height);
                assert_eq!(editor.preferences.scopes_visible, before.scopes_visible);
                assert!(!editor.document.dirty());
            });
        });
    }
}

#[test]
fn cancelling_guarded_new_from_rendering_preserves_tab_document_and_preferences() {
    let editor = fixture();
    editor
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Rendering);
    let project = editor.document.accepted().project.clone();
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.file_action(FileAction::New, cx));
        app.pump();
        app.update(|editor| {
            assert!(editor.document.files.pending() && editor.dialogs.is_open());
            assert_eq!(
                editor.document.presentation.inspector_tab.get(),
                crate::editor::ui::InspectorTab::Rendering
            );
            for _ in 0..3 {
                app_frame(editor, &context, vec![]);
            }
            let preferences = editor.preferences.clone();
            let labels = app_frame(editor, &context, vec![]);
            let cancel = labels
                .iter()
                .find(|(s, _)| s == "Cancel")
                .unwrap()
                .1
                .center();
            for pressed in [true, false] {
                app_frame(editor, &context, pointer(cancel, pressed));
            }
            assert!(!editor.dialogs.is_open());
            assert_eq!(editor.preferences, preferences);
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.document.files.pending());
            assert_eq!(
                editor.document.presentation.inspector_tab.get(),
                crate::editor::ui::InspectorTab::Rendering
            );
            assert_eq!(editor.document.accepted().project, project);
            assert!(!editor.document.write.pending() && editor.document.export.operation.is_none());
        });
    });
}

#[test]
fn failed_open_and_successful_import_preserve_the_selected_tab() {
    let editor = fixture();
    crate::application::test_support::with_application(editor, |app| {
        let before = app.update(|editor| {
            editor
                .document
                .presentation
                .inspector_tab
                .set(crate::editor::ui::InspectorTab::Rendering);
            editor.document.accepted().project.clone()
        });
        app.enter(|editor, cx| editor.open_project("missing-project.antitone".into(), cx));
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.document.files.opening()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.presentation.inspector_tab.get(),
                crate::editor::ui::InspectorTab::Rendering
            );
            assert_eq!(editor.document.accepted().project, before);
        });
        app.update(|editor| editor.dialogs.answer_for_test("OK"));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("photo.dng");
        std::fs::copy(
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw/patches.dng"),
            &path,
        )
        .unwrap();
        app.enter(|editor, cx| editor.add_raws(vec![path], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.interaction_blocked() && !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.presentation.inspector_tab.get(),
                crate::editor::ui::InspectorTab::Rendering
            );
            assert_eq!(editor.document.accepted().project.sources.len(), 1);
        });
    });
}

#[test]
fn section_scope_and_filmstrip_preferences_restore_in_a_fresh_context_without_project_changes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("ui-preferences.json");
    let mut editor = fixture();
    with_registered_photo(&mut editor);
    editor
        .document
        .view()
        .set_id(editor.document.accepted().project.source_ids().next());
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 1.23456789;
    *editor.document.fixture() = editor
        .document
        .accepted()
        .save(
            &directory.path().join("project.json"),
            crate::project::Save::New,
        )
        .unwrap();
    let project = serde_json::to_value(&editor.document.accepted().project).unwrap();
    let context = egui::Context::default();
    let defaults = editor.cache_limits();
    editor.preference_store = Some(preferences::Store::open(path.clone(), defaults).unwrap().0);
    click_section_header(&mut editor, &context, "Calibration");
    editor
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Photo);
    click_section_header(&mut editor, &context, "White balance");
    click_section_header(&mut editor, &context, "Exposure");
    editor.scopes.visible = false;
    editor.scopes.height_ratio = 1.125;
    editor.preferences.filmstrip_height = 210.;
    editor.document.view().set_source_exposure(2.5);
    app_frame(&mut editor, &context, vec![]);
    assert_eq!(
        serde_json::to_value(&editor.document.accepted().project).unwrap(),
        project
    );
    assert!(!editor.document.dirty());
    host::App::on_exit(&mut editor);
    let (store, restored) = preferences::Store::open(path, defaults).unwrap();
    assert_eq!(restored, editor.preferences);
    assert!(!restored.sections["photo-exposure"]);
    assert!(!restored.sections["photo-white-balance"]);
    let mut reopened = fixture();
    with_registered_photo(&mut reopened);
    reopened.document.view().set_id(
        reopened
            .document
            .accepted()
            .project
            .sources
            .first()
            .map(|source| source.id),
    );
    reopened.apply_preferences(restored);
    reopened.preference_store = Some(store);
    let fresh = egui::Context::default();
    let roll = controls_frame(&mut reopened, &fresh, 315., vec![]);
    assert!(
        !roll
            .iter()
            .any(|(s, _)| s == "Gamma" || s == "Analyze roll…")
    );
    assert!(!reopened.scopes.visible);
    assert_eq!(reopened.scopes.height_ratio, 1.125);
    assert_eq!(reopened.preferences.filmstrip_height, 210.);
    assert_eq!(
        reopened.document.presentation.inspector_tab.get(),
        crate::editor::ui::InspectorTab::Conversion
    );
    assert_eq!(reopened.document.view().viewing().exposure, 0.);
    reopened
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Photo);
    let photo = controls_frame(&mut reopened, &fresh, 315., vec![]);
    assert_eq!(
        photo
            .iter()
            .filter(|(label, _)| label == "Exposure")
            .count(),
        1
    );
    assert!(!photo.iter().any(|(label, _)| label == "Warmth"));
    assert!(!photo.iter().any(|(s, _)| s == "Calibration"));
}

#[test]
fn all_stage_controls_are_reachable_at_normal_and_narrow_inspector_sizes() {
    for (width, height) in [(315., 800.), (270., 600.)] {
        for (tab, names) in [
            (
                crate::editor::ui::InspectorTab::Conversion,
                ["Calibration", "Toe", "Exposure"],
            ),
            (
                crate::editor::ui::InspectorTab::Photo,
                ["Layers", "Contrast", "Vibrance"],
            ),
            (
                crate::editor::ui::InspectorTab::Project,
                ["Exposure", "Contrast", "Vibrance"],
            ),
            (
                crate::editor::ui::InspectorTab::Rendering,
                ["LUT", "Reproduction", "Display P3"],
            ),
        ] {
            let mut editor = fixture();
            editor.document.presentation.inspector_tab.set(tab);
            for name in [
                "roll-orientation",
                "roll-flat-field",
                "roll-calibration",
                "roll-response",
                "roll-white-balance",
                "roll-exposure",
                "photo-composition",
                "photo-white-balance",
                "photo-exposure",
                "photo-contrast",
                "photo-saturation",
                "rendering-target",
            ] {
                editor.preferences.sections.insert(name.into(), true);
            }
            let context = egui::Context::default();
            let mut seen = std::collections::HashSet::new();
            let first = controls_frame_sized(&mut editor, &context, width, height, vec![]);
            let initial_tabs = first.iter().find(|(s, _)| s == "Conversion").unwrap().1;
            let scroll_top = initial_tabs.top();
            let scroll_point = egui::pos2(width * 0.5, (initial_tabs.bottom() + height) * 0.5);
            let scopes = first.iter().find(|(s, _)| s == "Scopes").unwrap().1;
            for frame in 0..180 {
                let events = if frame > 0 && frame % 10 == 0 {
                    vec![
                        egui::Event::PointerMoved(scroll_point),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            phase: egui::TouchPhase::Move,
                            delta: egui::vec2(0., -100.),
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]
                } else {
                    vec![]
                };
                let labels = controls_frame_sized(&mut editor, &context, width, height, events);
                assert_eq!(
                    labels.iter().find(|(s, _)| s == "Scopes").unwrap().1,
                    scopes
                );
                let tabs = labels.iter().find(|(s, _)| s == "Conversion").unwrap().1;
                for (label, rect) in labels {
                    if rect.top() > tabs.bottom().max(scroll_top)
                        && rect.bottom() < height - 8.
                        && rect.left() >= 0.
                        && rect.right() <= width
                    {
                        seen.insert(label.trim().to_owned());
                    }
                }
                if names.iter().all(|name| seen.contains(*name)) {
                    break;
                }
            }
            for name in names {
                assert!(
                    seen.contains(name),
                    "unreachable {name}: tab={tab:?} width={width} seen={seen:?}"
                );
            }
        }
    }
}

#[test]
fn crop_inspector_provides_draft_transaction_controls() {
    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Photo);
    editor.begin_crop();
    let draft = editor.document.crop_edit().unwrap().draft;
    for (width, height) in [(315., 800.), (270., 600.)] {
        let context = egui::Context::default();
        let labels = controls_frame_sized(&mut editor, &context, width, height, vec![]);
        for action in [
            "Turn left",
            "Turn right",
            "Flip horizontal",
            "Flip vertical",
            "Crop & straighten",
            "Repair",
        ] {
            assert!(labels.iter().any(|(s, _)| s == action));
        }
        let tabs = labels.iter().find(|(s, _)| s == "Photo").unwrap().1;
        for action in ["Apply", "Cancel"] {
            let rect = labels.iter().find(|(s, _)| s == action).unwrap().1;
            assert!(rect.bottom() < tabs.top());
        }
        assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
    }
}

#[test]
fn rendering_target_and_reset_preserve_grading_and_the_live_crop_draft() {
    let mut editor = fixture();
    editor
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Rendering);
    let grade = (
        editor.document.accepted().project.input.film_baseline(),
        editor.photo_settings(),
        editor.dmin(),
        editor.photo_crop(),
    );
    let context = egui::Context::default();
    let labels = controls_frame(&mut editor, &context, 315., vec![]);
    let selector = labels
        .iter()
        .find(|(s, _)| s == "Display P3")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        controls_frame(&mut editor, &context, 315., pointer(selector, pressed));
    }
    let menu = controls_frame(&mut editor, &context, 315., vec![]);
    let srgb = menu.iter().find(|(s, _)| s == "sRGB").unwrap().1.center();
    for pressed in [true, false] {
        controls_frame(&mut editor, &context, 315., pointer(srgb, pressed));
    }
    assert_eq!(editor.document.target(), OutputTarget::Srgb);
    assert_eq!(
        editor.document.accepted().project.rendering.display_target,
        OutputTarget::Srgb
    );
    assert_eq!(
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
            editor.photo_crop()
        ),
        grade
    );
    click_section_reset(&mut editor, &context, "Target");
    assert_eq!(editor.document.target(), OutputTarget::DisplayP3);
    editor.document.set_target(OutputTarget::Srgb);
    add_ready_fixture(&mut editor);
    editor.begin_crop();
    let draft = editor.document.crop_edit().unwrap().draft;
    click_section_reset(&mut editor, &context, "Target");
    assert_eq!(editor.document.target(), OutputTarget::DisplayP3);
    assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
    assert_eq!(
        (
            editor.document.accepted().project.input.film_baseline(),
            editor.photo_settings(),
            editor.dmin(),
            editor.photo_crop(),
        ),
        grade
    );
    editor.hosted_action(tool::Action::Dismiss);
    editor.document.set_target(OutputTarget::Srgb);
    click_section_reset(&mut editor, &context, "Target");
    assert_eq!(editor.document.target(), OutputTarget::DisplayP3);
    editor
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Photo);
    let context = egui::Context::default();
    let photo = controls_frame(&mut editor, &context, 315., vec![]);
    assert!(!photo.iter().any(|(s, _)| s == "Target"));
}
