use crate::editor::ui::test_support::{frame, key, pointer};
use crate::editor::{
    ui::icons::Icon,
    ui::{
        CONTROL_HEIGHT, INSPECTOR_ROW_HEIGHT, TextAction, ToolBar, ToolButton, ToolGroup,
        ToolIdentity,
    },
};
use egui::{Context, FullOutput};

fn group(title: &str, busy: bool, apply_enabled: bool) -> ToolGroup<'_> {
    ToolGroup {
        identity: ToolIdentity {
            icon: if matches!(title, "Crop" | "Flat-field") {
                Icon::Crop
            } else {
                Icon::Pick
            },
            title,
        },
        busy,
        dismiss: TextAction::new("Cancel").enabled(!busy),
        primary: Some(TextAction::new("Apply").primary().enabled(apply_enabled)),
    }
}

#[test]
fn role_actions_forward_custom_labels_and_independent_availability() {
    let context = Context::default();
    let (actions, output) = frame(&context, 315., true, vec![], |ui| {
        let group = ToolGroup {
            identity: ToolIdentity {
                icon: Icon::Crop,
                title: "Interaction",
            },
            busy: false,
            dismiss: TextAction::new("Discard").enabled(false),
            primary: Some(TextAction::new("Accept draft").primary()),
        };
        group.show_actions(ui, None).inner
    });
    let primary = actions.primary.unwrap();
    assert!(primary.enabled() && !actions.dismiss.enabled());
    assert_eq!(
        node(&output, "Accept draft").role(),
        egui::accesskit::Role::Button
    );
    assert_eq!(
        node(&output, "Discard").role(),
        egui::accesskit::Role::Button
    );
}

#[test]
fn tool_actions_leave_context_sensitive_dismiss_shortcuts_to_their_owner() {
    let context = Context::default();
    context.all_styles_mut(|style| {
        style.interaction.tooltip_delay = 0.;
        style.interaction.show_tooltips_only_when_still = false;
    });
    let render = |events| {
        frame(&context, 315., true, events, |ui| {
            group("Crop", false, true).show_actions(ui, None).inner
        })
    };
    let (actions, _) = render(vec![]);
    for (response, tooltip) in [(actions.primary.unwrap(), true), (actions.dismiss, false)] {
        render(vec![egui::Event::PointerMoved(response.rect.center())]);
        render(vec![]);
        render(vec![]);
        assert_eq!(
            egui::Tooltip::was_tooltip_open_last_frame(&context, response.id),
            tooltip
        );
    }
}

#[test]
fn tool_warning_has_reserved_space_reason_semantics_and_unchanged_actions() {
    let reason = "No crop proposal: retained frame measurements are missing";
    for width in [270., 315.] {
        let context = Context::default();
        let ((reserved, rect, cancel, apply), output) =
            frame(&context, width, true, vec![], |ui| {
                let group = group("Auto-crop", false, false);
                let reserved = group.width_actions(ui);
                let response = group.show_actions(ui, Some(reason));
                (
                    reserved,
                    response.response.rect,
                    response.inner.dismiss,
                    response.inner.primary.unwrap(),
                )
            });
        assert!(rect.width() <= reserved + 1. && rect.right() <= width);
        assert!(cancel.enabled() && !apply.enabled());
        assert_eq!(node(&output, "Tool warning").description(), Some(reason));
        assert_eq!(
            node(&output, "Tool warning").role(),
            egui::accesskit::Role::Image
        );
        assert!(!cancel.rect.intersects(apply.rect));
        let ((plain_cancel, plain_apply), _) = frame(&context, width, true, vec![], |ui| {
            let actions = group("Auto-crop", false, false)
                .show_actions(ui, None)
                .inner;
            (actions.dismiss, actions.primary.unwrap())
        });
        assert_eq!(
            cancel.id, plain_cancel.id,
            "cue changes must not move action focus to another widget"
        );
        assert_eq!(apply.id, plain_apply.id);
    }
}

fn node<'a>(output: &'a FullOutput, label: &str) -> &'a egui::accesskit::Node {
    &output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() != egui::accesskit::Role::TextRun
                && node.label().or_else(|| node.value()) == Some(label)
        })
        .unwrap_or_else(|| {
            panic!(
                "missing {label:?}; labels: {:?}",
                output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .map(|(_, node)| node.label().or_else(|| node.value()))
                    .collect::<Vec<_>>()
            )
        })
        .1
}

fn assert_icon_before_title(output: &FullOutput, title: &egui::accesskit::Node) {
    let title = title.bounds().unwrap();
    assert!(
        output.shapes.iter().any(|shape| {
            let bounds = shape
                .shape
                .visual_bounding_rect()
                .intersect(shape.clip_rect);
            bounds.is_positive()
                && f64::from(bounds.right()) <= title.x0
                && f64::from(bounds.bottom()) > title.y0
                && f64::from(bounds.top()) < title.y1
        }),
        "tool icon must be painted before its title"
    );
}

#[test]
fn toolbar_distinguishes_commands_active_tools_and_changed_state() {
    let context = Context::default();
    let ((turn, crop, repair), output) = frame(&context, 315., true, vec![], |ui| {
        ToolBar::INSPECTOR.show(ui, |ui| {
            let turn = ToolButton::command(Icon::TurnLeft, "Turn left", "Turn the photo.").show(ui);
            ToolBar::separator(ui);
            let crop =
                ToolButton::tool(Icon::Crop, "Crop & straighten", "Edit crop.", true).show(ui);
            let repair = ToolButton::tool(Icon::Repair, "Repair", "Paint over a blemish.", false)
                .changed(true)
                .show(ui);
            (turn, crop, repair)
        })
    });
    assert_eq!(node(&output, "Repair").description(), Some("Modified"));
    assert!(turn.enabled());
    assert!(crop.enabled());
    assert!(repair.enabled());
    assert_eq!(node(&output, "Crop & straighten").is_selected(), Some(true));
    assert_eq!(node(&output, "Turn left").toggled(), None);
    assert_eq!(
        node(&output, "Crop & straighten").toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    assert_eq!(
        node(&output, "Repair").toggled(),
        Some(egui::accesskit::Toggled::False)
    );
    assert_eq!(turn.rect.height(), INSPECTOR_ROW_HEIGHT);
    assert_eq!(crop.rect.height(), INSPECTOR_ROW_HEIGHT);
    assert_eq!(repair.rect.height(), INSPECTOR_ROW_HEIGHT);
    let between_groups = crop.rect.left() - turn.rect.right();
    let within_group = repair.rect.left() - crop.rect.right();
    assert!(between_groups > within_group);
}

#[test]
fn session_actions_measure_and_return_only_the_supplied_done_action() {
    let context = Context::default();
    for enabled in [true, false] {
        frame(&context, 315., true, vec![], |ui| {
            let group = ToolGroup {
                identity: ToolIdentity {
                    icon: Icon::Repair,
                    title: "Repair",
                },
                busy: !enabled,
                dismiss: TextAction::new("Done").enabled(enabled).primary(),
                primary: None,
            };
            let next = ui.next_auto_id();
            let measured = group.width_actions(ui);
            assert_eq!(ui.next_auto_id(), next);
            let response = group.show_actions(ui, None);
            assert!((response.response.rect.width() - measured).abs() < 1e-5);
            assert_eq!(response.response.rect.height(), CONTROL_HEIGHT);
            assert!(response.inner.primary.is_none());
            assert_eq!(response.inner.dismiss.enabled(), enabled);
        });
    }
}

#[test]
fn viewer_groups_keep_actions_ordered_contained_and_stable_across_frames() {
    for (scale, width, enabled, title) in [
        (1., 270., true, "Gamma neutral"),
        (2., 315., false, "Crop"),
        (2., 270., true, "Dmin"),
    ] {
        let context = Context::default();
        context.set_pixels_per_point(scale);
        frame(&context, width, enabled, vec![], |_| ());
        let render = || {
            frame(&context, width, enabled, vec![], |ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                ui.push_id("viewer", |ui| {
                    let response = ui
                        .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            group(title, false, title != "Dmin").show_actions(ui, None)
                        })
                        .inner;
                    (response, ui.button("Following"))
                })
                .inner
            })
        };
        let ((before, following_before), _) = render();
        let ((after, following_after), output) = render();
        assert_eq!(after.response.rect, before.response.rect);
        assert_eq!(after.response.id, before.response.id);
        assert_eq!(after.inner.dismiss.rect, before.inner.dismiss.rect);
        assert_eq!(
            after.inner.primary.as_ref().unwrap().rect,
            before.inner.primary.as_ref().unwrap().rect
        );
        assert_eq!(after.inner.dismiss.id, before.inner.dismiss.id);
        assert_eq!(
            after.inner.primary.as_ref().unwrap().id,
            before.inner.primary.as_ref().unwrap().id
        );
        assert_eq!(following_after.id, following_before.id);
        assert_ne!(
            after.inner.dismiss.id,
            after.inner.primary.as_ref().unwrap().id
        );
        assert_ne!(after.inner.primary.as_ref().unwrap().id, following_after.id);
        assert_eq!(
            after.inner.primary.as_ref().unwrap().rect.height(),
            CONTROL_HEIGHT
        );
        assert_eq!(after.response.rect.height(), CONTROL_HEIGHT);
        assert_eq!(after.inner.dismiss.enabled(), enabled);
        assert_eq!(
            after.inner.primary.as_ref().unwrap().enabled(),
            enabled && title != "Dmin"
        );
        assert!(after.response.rect.contains_rect(after.inner.dismiss.rect));
        assert!(
            after
                .response
                .rect
                .contains_rect(after.inner.primary.as_ref().unwrap().rect)
        );
        assert!(
            after.inner.dismiss.rect.right() <= after.inner.primary.as_ref().unwrap().rect.left()
        );
        let title_node = node(&output, &format!("Active tool: {title}"));
        assert_icon_before_title(&output, title_node);
        let title_bounds = title_node.bounds().unwrap();
        assert!(title_bounds.x1 < f64::from(after.inner.dismiss.rect.left()));
        let fill = |response: &egui::Response| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.rect == response.rect => Some(rect.fill),
                    _ => None,
                })
                .unwrap()
        };
        assert_ne!(
            fill(after.inner.primary.as_ref().unwrap()),
            fill(&after.inner.dismiss)
        );
        for (name, response) in [
            ("Cancel", &after.inner.dismiss),
            ("Apply", after.inner.primary.as_ref().unwrap()),
        ] {
            let action = node(&output, name);
            assert_eq!(action.role(), egui::accesskit::Role::Button);
            assert_eq!(action.is_disabled(), !response.enabled());
            let text = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => Some(text),
                    _ => None,
                })
                .unwrap();
            let label = text.galley.rect.translate(text.pos.to_vec2());
            assert!(label.left() >= response.rect.left() + 7.);
            assert!(label.right() <= response.rect.right() - 7.);
        }
    }
}

#[test]
fn complete_width_matches_allocation_without_changing_ids_or_layout() {
    for scale in [1., 2.] {
        for width in [315., 270.] {
            for custom in [true, false] {
                for framed in [true, false] {
                    for busy in [true, false] {
                        let context = Context::default();
                        context.set_pixels_per_point(scale);
                        frame(&context, width, true, vec![], |ui| {
                            ui.spacing_mut().item_spacing.x = if custom { 7. } else { 4. };
                            ui.visuals_mut().button_frame = framed;
                            if custom {
                                ui.style_mut().override_font_id =
                                    Some(egui::FontId::monospace(17.));
                                ui.spacing_mut().button_padding = egui::vec2(10., 5.);
                            }
                            let group = group("Gamma neutral", busy, !busy);
                            let id = ui.next_auto_id();
                            let available = ui.available_rect_before_wrap();
                            let measured = group.width_actions(ui);
                            assert_eq!(ui.next_auto_id(), id);
                            assert_eq!(ui.available_rect_before_wrap(), available);
                            let response = group.show_actions(ui, None);
                            let expected = measured.min(available.width());
                            assert!(
                                (response.response.rect.width() - expected).abs() < 1e-5,
                                "natural {measured}, expected {expected}, allocated {:?}, scale {scale}, custom {custom}, framed {framed}, busy {busy}",
                                response.response.rect
                            );
                        });
                    }
                }
            }
        }
    }
}

#[test]
fn busy_identity_changes_semantics_without_moving_actions_or_frame() {
    let context = Context::default();
    let render = |busy| {
        frame(&context, 270., true, vec![], |ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            group("Dmin", busy, !busy).show_actions(ui, None)
        })
    };
    let (idle, idle_output) = render(false);
    let (busy, busy_output) = render(true);
    assert_eq!(idle.response.rect, busy.response.rect);
    assert_eq!(idle.inner.dismiss.rect, busy.inner.dismiss.rect);
    assert_eq!(
        idle.inner.primary.as_ref().unwrap().rect,
        busy.inner.primary.as_ref().unwrap().rect
    );
    assert_eq!(
        node(&idle_output, "Active tool: Dmin").bounds(),
        node(&busy_output, "Active tool: Dmin · Working").bounds()
    );
    for name in ["Cancel", "Apply"] {
        assert_eq!(
            node(&busy_output, name).role(),
            egui::accesskit::Role::Button
        );
        assert!(node(&busy_output, name).is_disabled());
        assert!(!node(&idle_output, name).is_disabled());
    }
    // Busy affects identity only; availability is explicitly supplied by the controller.
    assert!(
        frame(&context, 270., true, vec![], |ui| {
            group("Dmin", true, true)
                .show_actions(ui, None)
                .inner
                .primary
                .as_ref()
                .unwrap()
                .enabled()
        })
        .0
    );
}

#[test]
fn group_preserves_tab_order_and_blocks_actions_when_it_becomes_busy() {
    let context = Context::default();
    let render = |busy, events| {
        frame(&context, 270., true, events, |ui| {
            group("Dmin", busy, !busy).show_actions(ui, None).inner
        })
    };
    let (actions, _) = render(false, vec![]);
    actions.dismiss.request_focus();
    render(false, key(egui::Key::Tab));
    assert_eq!(
        context.memory(|memory| memory.focused()),
        Some(actions.primary.as_ref().unwrap().id)
    );
    render(false, pointer(actions.dismiss.rect.center(), true));
    assert!(
        !render(true, pointer(actions.dismiss.rect.center(), false))
            .0
            .dismiss
            .clicked()
    );
    context.memory_mut(|memory| memory.request_focus(actions.primary.unwrap().id));
    assert!(
        !render(true, key(egui::Key::Space))
            .0
            .primary
            .unwrap()
            .clicked()
    );
    let (restored, _) = render(false, vec![]);
    assert!(!restored.dismiss.clicked() && !restored.primary.unwrap().clicked());
}

#[test]
fn docked_actions_keep_the_tool_identifiable_and_respect_availability() {
    // The drawer gets the inspector's inner width, not the whole side panel.
    for width in [253., 270., 315.] {
        for (title, primary, dismiss) in [
            ("Find dust", Some("Create 124 repairs"), "Cancel"),
            ("Analyze", Some("Analyze roll"), "Cancel"),
            ("Repair", None, "Done"),
            ("New radial gradient", None, "Cancel"),
        ] {
            for busy in [false, true] {
                let context = Context::default();
                let (actions, output) = frame(&context, width, true, vec![], |ui| {
                    let mut group = group(title, busy, !busy);
                    group.primary =
                        primary.map(|label| TextAction::new(label).primary().enabled(!busy));
                    if dismiss == "Done" {
                        group.dismiss = TextAction::new(dismiss).enabled(!busy).primary();
                    }
                    group.drawer_actions(ui, None)
                });
                let name = format!(
                    "Active tool: {title}{}",
                    if busy { " · Working" } else { "" }
                );
                let identity = node(&output, &name).bounds().unwrap();
                assert!(
                    identity.width() > 0. && identity.x1 <= f64::from(actions.dismiss.rect.left())
                );
                assert!(
                    output.shapes.iter().any(|shape| matches!(
                        &shape.shape, egui::Shape::Text(text)
                            if text.galley.job.text == title && !text.galley.elided
                    )),
                    "{title} truncated at {width}"
                );
                let accent = context.global_style().visuals.selection.stroke.color;
                let prominent =
                    |button: &egui::Response| {
                        output.shapes.iter().any(|shape| matches!(
                        &shape.shape, egui::Shape::Rect(rect)
                            if rect.fill == accent && rect.rect.contains(button.rect.center())
                    ))
                    };
                assert_eq!(prominent(&actions.dismiss), !busy && dismiss == "Done");
                assert_eq!(actions.dismiss.enabled(), !busy);
                assert!(actions.dismiss.rect.right() <= width);
                assert_eq!(primary.is_some(), actions.primary.is_some());
                if let Some(action) = actions.primary {
                    assert_eq!(action.enabled(), !busy);
                    assert_eq!(prominent(&action), !busy);
                    assert!(actions.dismiss.rect.right() <= action.rect.left());
                    assert!(action.rect.right() <= width);
                }
            }
        }
    }
}
