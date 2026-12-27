//! Shared egui components and visual conventions. Features compose them and own application state.

mod actions;
pub(super) use actions::{InspectorAction, TextAction, style_standalone_action};

mod application;
pub(super) use application::{app_header, app_icon, wordmark};

mod balance;
pub(super) use balance::{
    BalanceControl, ColorControl, balance_pick_tool, white_balance_picker, white_balance_section,
};

mod cards;
pub(super) use cards::{ContactSheetCard, ContactSheetLayout, Reveal};

mod dialogs;
pub(super) use dialogs::{
    DecisionDialog, Dialog, DialogAction, DialogChoice, DialogRole, ExternalLink,
};

mod drawer;
pub(super) use drawer::DrawerBody;

mod feedback;
pub(super) use feedback::{ContextualStatus, FeedbackDialog, Severity, StatusLevel, status_icon};

mod footer;
#[cfg(test)]
pub(super) use footer::FOOTER_HEIGHT;
pub(super) use footer::{ActivityCancel, FooterActivity, status_footer};

pub(super) mod icons;
pub(super) use icons::Icon;

mod grade;
pub(super) use grade::GradeControls;

mod inspector;
pub(super) use inspector::{
    ChoiceLabel, INSPECTOR_ROW_HEIGHT, InspectorTab, PARAMETER_GAP, PARAMETER_NUMERIC_WIDTH,
    PARAMETER_SLIDER_HEIGHT, SectionBody, SectionHeader, SectionLead, SectionTool, choice_field,
    collect_expansion, draggable_icon_row, input_selector, inspector_dropdown, inspector_row,
    inspector_spacing, inspector_tabs, labelled_inspector_dropdown, labelled_row, labelled_row_at,
    restore_expansion, section, section_disclosure, section_mixed, section_parameters,
    section_with_lead, section_with_trailing_tools,
};

mod interaction;
pub(super) use interaction::{
    ControlResponse, focused_delete, numeric_cancelled, surrender_keyboard_focus,
};

mod parameter;
pub(super) use parameter::{DEFAULT_EXPOSURE, ParameterRow};

mod pass;
pub(super) use pass::{Pass, Widgets};

mod popovers;
pub(super) use popovers::{command_menu, control_popover};

mod progress;
pub(super) use progress::{Progress, ProgressContent, spinner};

mod segments;
pub(super) use segments::{SegmentLayout, Segments};

mod theme;
pub(super) use theme::{
    CONTROL_HEIGHT, configure_branding, configure_fonts, instrument_font, instrument_label,
    instrument_readout,
};

mod tools;
pub(super) use tools::{ToolBar, ToolButton, ToolGroup, ToolIdentity, drawer_body};

mod viewer;
pub(super) use viewer::{ViewerBar, viewer_surface};

#[cfg(test)]
pub(in crate::editor) mod test_support;

#[cfg(test)]
mod tests {
    use super::theme::INSCRIPTION;
    use super::*;
    use egui::{Context, Pos2, Rect};

    #[test]
    fn shared_components_inherit_interaction_colours_without_tinting_photographic_surfaces() {
        let mut tool_fills = Vec::new();
        for accent in [INSCRIPTION, egui::Color32::from_rgb(71, 143, 207)] {
            let context = Context::default();
            super::configure_fonts(&context);
            let mut rectangles = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(600., 320.))),
                    ..Default::default()
                },
                |ui| {
                    configure_branding(ui);
                    assert_eq!(ui.visuals().selection.stroke.color, INSCRIPTION);
                    assert_eq!(ui.visuals().hyperlink_color, INSCRIPTION);
                    // A second accent detects components that hard-code the current brand colour.
                    ui.visuals_mut().selection.stroke.color = accent;
                    ui.visuals_mut().selection.bg_fill = accent.gamma_multiply(0.25);
                    let action = TextAction::new("Apply").primary().show(ui);
                    let mut selected = super::InspectorTab::Photo;
                    super::inspector_tabs(ui, &mut selected);
                    let panel_painter =
                        ui.painter().with_clip_rect(ui.available_rect_before_wrap());
                    let tool_body = drawer_body(ui, &panel_painter, |ui| ui.label("Tool details"));
                    let layout = super::ContactSheetLayout::new(100., false);
                    let (id, cell) = ui.allocate_space(layout.size());
                    let card =
                        layout.begin(ui, cell.min, id, true, false, Some(egui::Sense::click()));
                    rectangles = Some((action.rect, card.response.rect, tool_body.rect));
                },
            );
            output.textures_delta.clear();
            let (action, card, tool_body) = rectangles.unwrap();
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Rect(rect) if rect.rect == action && rect.fill == accent.gamma_multiply(0.25))));
            let tool_fill = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.contains_rect(tool_body)
                            && rect.fill != egui::Color32::TRANSPARENT =>
                    {
                        Some(rect)
                    }
                    _ => None,
                })
                .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
                .unwrap()
                .fill;
            tool_fills.push(tool_fill);
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::LineSegment { points, stroke } if points[0].y == points[1].y
                    && stroke.color == accent)));
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Rect(rect) if rect.rect == card && rect.stroke.color == accent
                    && rect.fill.r() == rect.fill.g() && rect.fill.g() == rect.fill.b())));
        }
        assert_ne!(
            tool_fills[0], tool_fills[1],
            "tool emphasis must follow the supplied accent"
        );
    }
}
