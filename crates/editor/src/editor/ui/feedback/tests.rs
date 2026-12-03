use super::*;
use crate::editor::ui::test_support::{key, pointer};
use egui::{Event, FullOutput, Pos2, Rect};
use egui_kittest::{Harness, kittest::Queryable};

fn frame(
    context: &Context,
    width: f32,
    severity: Severity,
    events: Vec<Event>,
    details: &str,
    escape_available: bool,
) -> (bool, FullOutput) {
    context.enable_accesskit();
    let mut acknowledged = false;
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 600.))),
            events,
            ..Default::default()
        },
        |ui| {
            acknowledged = FeedbackDialog {
                severity,
                title: "Operation could not complete",
                explanation: "Your accepted settings are unchanged. Review the details before trying again.",
                details,
            }
            .show(ui.ctx(), Id::new("test-feedback"), escape_available);
        },
    );
    output.textures_delta.clear();
    (acknowledged, output)
}

fn text(output: &FullOutput, label: &str) -> Option<Rect> {
    output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.job.text == label => {
            Some(Rect::from_min_size(text.pos, text.galley.size()))
        }
        _ => None,
    })
}

#[test]
fn severity_is_written_accessible_and_visually_distinct_with_safe_acknowledgement() {
    for (severity, label) in [
        (Severity::Information, "Information"),
        (Severity::Warning, "Warning"),
        (Severity::Error, "Error"),
    ] {
        let context = Context::default();
        frame(&context, 800., severity, vec![], "technical reason", true);
        let (_, output) = frame(&context, 800., severity, vec![], "technical reason", true);
        assert!(text(&output, label).is_some());
        assert!(text(&output, "technical reason").is_none());
        assert!(text(&output, "Details").is_some());
        let nodes = &output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes;
        let disclosure = nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Details"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(disclosure.width() > 0. && disclosure.height() > 0.);
        let area = context.memory(|memory| memory.area_rect(Id::new("test-feedback")).unwrap());
        assert!(area.contains_rect(text(&output, "Details").unwrap()));
        assert!(nodes.iter().any(|(_, node)| node.value() == Some(label)));
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.label() == Some("OK") && !node.is_disabled())
        );
        let expected = match severity {
            Severity::Information => context.global_style().visuals.selection.stroke.color,
            Severity::Warning => context.global_style().visuals.warn_fg_color,
            Severity::Error => context.global_style().visuals.error_fg_color,
        };
        assert!(output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(text) => {
                text.galley.job.text == label
                    && text.galley.job.sections[0].format.color == expected
            }
            _ => false,
        }));
        for pressed in [true, false] {
            assert!(
                !frame(
                    &context,
                    800.,
                    severity,
                    pointer(egui::pos2(20., 20.), pressed),
                    "technical reason",
                    true
                )
                .0
            );
        }
        assert!(
            !frame(
                &context,
                800.,
                severity,
                key(egui::Key::Escape),
                "technical reason",
                false
            )
            .0
        );
        assert!(
            frame(
                &context,
                800.,
                severity,
                key(egui::Key::Escape),
                "technical reason",
                true
            )
            .0
        );
        assert!(
            frame(
                &context,
                800.,
                severity,
                key(egui::Key::Enter),
                "technical reason",
                true
            )
            .0
        );
    }
}

#[test]
fn technical_disclosure_owns_focus_is_bounded_and_does_not_join_inspector_preferences() {
    for width in [800., 320., 260.] {
        let context = Context::default();
        let preferences = std::collections::BTreeMap::from([("photo-contrast".into(), true)]);
        inspector::restore_expansion(&context, preferences.clone());
        let details =
            "Very long technical explanation and /a/long/path/to/a/source-file.ARW\n".repeat(100);
        frame(&context, width, Severity::Error, vec![], &details, true);
        let (_, output) = frame(&context, width, Severity::Error, vec![], &details, true);
        let point = text(&output, "Details").unwrap().center();
        for pressed in [true, false] {
            assert!(
                !frame(
                    &context,
                    width,
                    Severity::Error,
                    pointer(point, pressed),
                    &details,
                    true
                )
                .0
            );
        }
        let (_, output) = frame(&context, width, Severity::Error, vec![], &details, true);
        assert!(text(&output, &details).is_some());
        let area = context.memory(|memory| memory.area_rect(Id::new("test-feedback")).unwrap());
        assert!(area.height() < 580., "{area:?}");
        assert!(area.min.x >= 7. && area.max.x <= width - 7.);
        assert!(area.contains_rect(text(&output, "OK").unwrap()));
        let focused = context.memory(|memory| memory.focused().unwrap());
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        assert!(
            !nodes
                .iter()
                .any(|(id, node)| id.0 == focused.value() && node.label() == Some("OK"))
        );
        assert_eq!(
            context.read_response(focused).unwrap().layer_id.id,
            Id::new("test-feedback")
        );
        assert!(
            !frame(
                &context,
                width,
                Severity::Error,
                key(egui::Key::Enter),
                &details,
                true
            )
            .0
        );
        assert_eq!(inspector::collect_expansion(&context), preferences);
    }
}

#[test]
fn compact_failure_is_passive_bounded_and_preserves_other_controls() {
    for width in [800., 260.] {
        let reason = "Preview not updated — showing previous image: not enough graphics memory";
        let mut harness = Harness::builder()
            .with_size(egui::vec2(width, 600.))
            .build_ui_state(
                |ui, clicks: &mut usize| {
                    egui::Panel::bottom("status")
                        .exact_size(crate::editor::ui::ACTIVITY_BAR_HEIGHT)
                        .show(ui, |ui| {
                            ContextualStatus::new(StatusLevel::Error, reason).compact(ui);
                        });
                    if ui.button("Other action").clicked() {
                        *clicks += 1;
                    }
                },
                0,
            );
        harness.run();
        assert!(harness.query_by_label(reason).is_some());
        assert!(harness.query_by_label("Retry").is_none());
        assert!(harness.query_by_label("Details").is_none());
        let response = harness.get_by_label(reason).rect();
        assert!(response.left() >= 0. && response.right() <= width);
        assert!(response.height() <= crate::editor::ui::ACTIVITY_BAR_HEIGHT);
        assert!(response.top() > harness.get_by_label("Other action").rect().bottom());
        harness.get_by_label("Other action").click();
        harness.run();
        assert_eq!(*harness.state(), 1);
        assert!(harness.query_by_label(reason).is_some());
    }
}

#[test]
fn compact_failure_remains_visible_in_a_disabled_parent() {
    let reason = "Preview unavailable: calculation failed";
    let mut harness = Harness::new_ui(|ui| {
        ui.add_enabled_ui(false, |ui| {
            ContextualStatus::new(StatusLevel::Error, reason).compact(ui);
        });
    });
    harness.run();
    assert!(harness.query_by_label(reason).is_some());
    assert!(
        harness
            .query_all_by_role(egui::accesskit::Role::Button)
            .next()
            .is_none()
    );
}
