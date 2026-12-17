use super::{
    CONTROL_HEIGHT,
    icons::{self, Icon},
};
use egui::{Response, Ui};

/// Inspector rows are tighter than general application controls; the inspector is
/// scanned continuously while grading, so density there is worth more than everywhere else.
pub(in crate::editor) const INSPECTOR_ROW_HEIGHT: f32 = 24.;
const INSPECTOR_TAB_HEIGHT: f32 = 36.;
pub(in crate::editor) const INSPECTOR_ITEM_GAP: f32 = 4.;
pub(in crate::editor) const INSPECTOR_SECTION_GAP: f32 = 5.;
pub(in crate::editor) const INSPECTOR_BODY_GAP: f32 = 3.;
// Group boundaries add to the normal item gap. A leading action also has
// breathing room above and below, independent of the next group's layout.
pub(super) const CONTROL_GROUP_GAP: f32 = 4.;
const LEAD_ACTION_INSET: i8 = 4;
const PARAMETER_GROUP_GAP: f32 = 6.;
const DISCLOSURE_GUTTER: i8 = 24;
pub(in crate::editor) const PARAMETER_SLIDER_HEIGHT: f32 = 20.;
pub(in crate::editor) const PARAMETER_NUMERIC_WIDTH: f32 = 58.;
/// Shared name column, including parameter rows alongside companion controls.
const INSPECTOR_NAME_WIDTH: f32 = 70.;
/// Adjacent value rows sit closer together than sections or shelves.
pub(in crate::editor) const PARAMETER_GAP: f32 = 2.;
/// One spacing scale for the inspector column; the rest of the application keeps its own.
pub(in crate::editor) fn inspector_spacing(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = INSPECTOR_ITEM_GAP;
    ui.spacing_mut().interact_size.y = INSPECTOR_ROW_HEIGHT;
    // Dense rows put value and section actions near the right edge. Reserve a band for the
    // floating scroll bar so they cannot steal their pointer input.
    ui.spacing_mut().scroll.floating_allocated_width = 12.;
}

/// A name aligned against its control within the row's name column.
pub(super) fn name_label(ui: &mut Ui, text: &str) -> Response {
    ui.allocate_ui_with_layout(
        egui::vec2(INSPECTOR_NAME_WIDTH, INSPECTOR_ROW_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.set_min_width(INSPECTOR_NAME_WIDTH);
            ui.add(egui::Label::new(text).truncate().selectable(false))
        },
    )
    .inner
}

/// A fixed-name inspector row with a right-aligned group of ordinary egui controls.
pub(in crate::editor) fn inspector_row<R>(
    ui: &mut Ui,
    label: &str,
    controls: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> egui::InnerResponse<R> {
    icons::row_at(ui, INSPECTOR_ROW_HEIGHT, |ui| {
        let label = name_label(ui, label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            controls(ui, label.id)
        })
        .inner
    })
}

/// One label and a right-aligned control group; supplies the label ID without an extra ID scope.
pub(in crate::editor) fn labelled_row<R>(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    controls: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> egui::InnerResponse<R> {
    labelled_row_at(ui, CONTROL_HEIGHT, label, help, controls)
}

/// One label and a right-aligned control group at a caller-chosen row height.
pub(in crate::editor) fn labelled_row_at<R>(
    ui: &mut Ui,
    height: f32,
    label: &str,
    help: Option<&str>,
    controls: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> egui::InnerResponse<R> {
    icons::row_at(ui, height, |ui| {
        let label = ui.label(label);
        let label_id = label.id;
        if let Some(help) = help {
            label.on_hover_text(help);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            controls(ui, label_id)
        })
        .inner
    })
}

pub(in crate::editor) enum ChoiceLabel<'a> {
    Name(&'a str),
    LabelledBy(egui::Id),
}

/// A choice control for an existing row. The caller owns layout and the choices.
pub(in crate::editor) fn choice_field<R>(
    ui: &mut Ui,
    id: &str,
    label: ChoiceLabel<'_>,
    selected: &str,
    width: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let mut response = egui::ComboBox::from_id_salt(id)
        .width(width.min(ui.available_width()))
        .truncate()
        .selected_text(selected)
        .show_ui(ui, contents);
    match label {
        ChoiceLabel::Name(name) => response.response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(
                egui::WidgetType::ComboBox,
                response.response.enabled(),
                name,
            );
            info.current_text_value = Some(selected.into());
            info
        }),
        ChoiceLabel::LabelledBy(id) => {
            response.response = response.response.labelled_by(id);
        }
    }
    response
}

/// A full-width inspector selection; the enclosing section supplies its visible heading.
pub(in crate::editor) fn inspector_dropdown<R>(
    ui: &mut Ui,
    id: &str,
    name: &str,
    selected: &str,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = CONTROL_HEIGHT;
        let width = ui.available_width();
        choice_field(ui, id, ChoiceLabel::Name(name), selected, width, contents)
    })
    .inner
}

/// Full-width selector with its own visible label inside a multi-control section.
pub(in crate::editor) fn labelled_inspector_dropdown<R>(
    ui: &mut Ui,
    id: &str,
    name: &str,
    selected: &str,
    contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    ui.label(name);
    inspector_dropdown(ui, id, name, selected, contents)
}

/// Inspector reset sits on the row it resets, so it shares that row's height.
fn reset_button_at(ui: &mut Ui, enabled: bool, name: &str, size: f32) -> Response {
    let name = format!("Reset {name}");
    icons::button_at(ui, Icon::Reset, enabled, &name, &name, size)
}

#[derive(Clone, Default)]
struct SectionExpansion(std::collections::BTreeMap<String, bool>);

pub fn restore_expansion(ctx: &egui::Context, sections: std::collections::BTreeMap<String, bool>) {
    ctx.data_mut(|data| {
        data.insert_temp(
            egui::Id::new("inspector-expansion"),
            SectionExpansion(sections),
        )
    });
}

pub fn collect_expansion(ctx: &egui::Context) -> std::collections::BTreeMap<String, bool> {
    ctx.data_mut(|data| data.remove_temp::<SectionExpansion>(egui::Id::new("inspector-expansion")))
        .unwrap_or_default()
        .0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::editor) enum InspectorTab {
    #[default]
    Conversion,
    Photo,
    Project,
    Rendering,
}

pub(in crate::editor) fn inspector_tabs(ui: &mut Ui, selected: &mut InspectorTab) {
    // One allocation avoids fractional button widths growing the sidebar and changing Fit.
    let (bar, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), INSPECTOR_TAB_HEIGHT),
        egui::Sense::hover(),
    );
    let tabs = [
        (
            InspectorTab::Conversion,
            Icon::Conversion,
            "Conversion",
            "Interpret the input and set the film baseline.",
        ),
        (
            InspectorTab::Photo,
            Icon::Photo,
            "Photo",
            "Grade this photograph with adjustment layers.",
        ),
        (
            InspectorTab::Project,
            Icon::Project,
            "Project",
            "Grade all photographs after their individual adjustments and before rendering.",
        ),
        (
            InspectorTab::Rendering,
            Icon::Rendering,
            "Rendering",
            "Set film texture, colour treatments and the display target.",
        ),
    ];
    let gap = 12.;
    let width = (bar.width() - gap * (tabs.len() - 1) as f32) / tabs.len() as f32;
    let seam = bar.bottom() - 1.;
    let mut left = bar.left();
    let cells = tabs.map(|(tab, icon, label, help)| {
        let rect = egui::Rect::from_min_max(
            egui::pos2(left, bar.top()),
            egui::pos2(left + width, bar.bottom()),
        );
        left += width + gap;
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("inspector-tab", tab)),
            egui::Sense::click(),
        );
        if response.clicked() && *selected != tab {
            *selected = tab;
            if !response.has_focus() {
                super::surrender_keyboard_focus(ui.ctx());
            }
        }
        (tab, icon, label, help, response)
    });

    let neutral = ui.visuals().widgets.noninteractive;
    let accent = ui.visuals().selection.stroke.color;
    ui.painter().hline(bar.x_range(), seam, neutral.bg_stroke);
    for (index, (tab, icon, label, help, response)) in cells.into_iter().enumerate() {
        let active = *selected == tab;
        let rect = response.rect;
        let visuals = ui.style().interact(&response);
        if index != 0 {
            Icon::ChevronRight.paint_at_size(
                ui,
                egui::pos2(rect.left() - gap * 0.5, rect.center().y),
                10.,
                neutral.fg_stroke,
            );
        }
        if !active && (response.hovered() || response.is_pointer_button_down_on()) {
            ui.painter()
                .rect_filled(rect.shrink(2.), 3., visuals.weak_bg_fill);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(2.),
                3.,
                visuals.fg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        if active {
            ui.painter()
                .hline(rect.x_range(), seam, egui::Stroke::new(1.5, accent));
        }

        let color = if active {
            accent
        } else {
            visuals.fg_stroke.color
        };
        icon.paint_at_size(ui, rect.center(), 20., egui::Stroke::new(1.65, color));
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                response.enabled(),
                active,
                label,
            )
        });
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_role(egui::accesskit::Role::Tab);
            node.set_selected(active);
            node.set_description(help);
        });
        let tooltip = |ui: &mut Ui| {
            ui.strong(label);
            ui.label(help);
        };
        if response.has_focus() {
            egui::Tooltip::for_widget(&response).show(tooltip);
        } else {
            response.on_hover_ui(tooltip);
        }
    }
}

/// Requests an input interpretation; the selected segment reflects the accepted value.
pub(in crate::editor) fn input_selector(ui: &mut Ui, negative: bool, enabled: bool) -> bool {
    let mut next = negative;
    SectionLead::First.space(ui);
    ui.add_enabled_ui(enabled, |ui| {
        icons::row(ui, |ui| {
            super::Segments {
                choices: &[
                    (true, Icon::FilmFrame, "Film negative"),
                    (false, Icon::Sensor, "Digital"),
                ],
                height: INSPECTOR_ROW_HEIGHT,
                layout: super::SegmentLayout::Fill,
            }
            .show(ui, &mut next);
        });
    });
    next
}

/// A full-width selection/drag row with independent tool and enable columns.
pub fn draggable_icon_row(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    selected: bool,
    enabled: Option<&mut bool>,
    tool: Option<super::ToolButton<'_>>,
) -> (Response, Option<Response>, Option<Response>) {
    let height = INSPECTOR_ROW_HEIGHT;
    let (rect, allocated) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let action_width = if enabled.is_some() {
        2. * height
    } else if tool.is_some() {
        height
    } else {
        0.
    };
    let select_rect = egui::Rect::from_min_max(rect.min, rect.max - egui::vec2(action_width, 0.));
    let response = ui.interact(
        select_rect,
        allocated.id.with("select"),
        egui::Sense::click_and_drag(),
    );
    let visuals = ui.style().interact_selectable(&response, selected);
    ui.painter().rect(
        rect,
        visuals.corner_radius,
        visuals.weak_bg_fill,
        visuals.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let foreground = if enabled.as_deref() == Some(&false) {
        ui.visuals().weak_text_color()
    } else {
        visuals.fg_stroke.color
    };
    icon.paint(
        ui,
        egui::Rect::from_center_size(
            rect.left_center() + egui::vec2(14., 0.),
            egui::vec2(16., 16.),
        ),
        egui::Stroke::new(visuals.fg_stroke.width, foreground),
    );
    let text = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (select_rect.width() - 38.).max(1.),
        egui::TextStyle::Button,
    );
    let truncated = text.elided;
    ui.painter().galley_with_override_text_color(
        egui::pos2(rect.left() + 30., rect.center().y - text.size().y * 0.5),
        text,
        foreground,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_selected(selected));
    let tool = tool.map(|tool| {
        let tool_rect =
            egui::Rect::from_min_size(select_rect.right_top(), egui::Vec2::splat(height));
        ui.put(tool_rect, |ui: &mut Ui| {
            ui.spacing_mut().interact_size.y = height;
            tool.show(ui)
        })
    });
    let toggle = enabled.map(|enabled| {
        let name = format!("Enable {label}");
        let help = format!("{} {label}", if *enabled { "Disable" } else { "Enable" });
        let toggle_rect = egui::Rect::from_min_size(
            rect.right_top() - egui::vec2(height, 0.),
            egui::Vec2::splat(height),
        );
        let mut response = ui.put(toggle_rect, |ui: &mut Ui| {
            ui.scope(|ui| {
                if !*enabled {
                    let color = ui.visuals().weak_text_color();
                    let widgets = &mut ui.visuals_mut().widgets;
                    for state in [
                        &mut widgets.inactive,
                        &mut widgets.hovered,
                        &mut widgets.active,
                    ] {
                        state.fg_stroke.color = color;
                    }
                }
                icons::button_at(ui, Icon::Power, true, &name, &help, height)
            })
            .inner
        });
        if response.clicked() {
            *enabled = !*enabled;
            response.mark_changed();
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Checkbox,
                response.enabled(),
                *enabled,
                &name,
            )
        });
        response
    });
    let response = if truncated {
        response.on_hover_text(label)
    } else {
        response
    };
    (response, toggle, tool)
}

/// An icon action associated with a group of inspector controls.
#[derive(Clone, Copy)]
pub struct SectionTool<'a> {
    pub icon: Icon,
    pub enabled: bool,
    pub name: &'a str,
    pub help: &'a str,
}

impl SectionTool<'_> {
    pub(super) fn show(self, ui: &mut Ui, height: f32) -> Response {
        icons::button_at(ui, self.icon, self.enabled, self.name, self.help, height)
    }
}

pub struct SectionHeader<'a> {
    pub summary: &'a str,
    pub changed: bool,
    pub reset: Option<bool>,
    /// Trailing header action, right of the reset, drawn only for inspector sections.
    pub tool: Option<SectionTool<'a>>,
    /// None keeps transactional/pinned controls visible without a disclosure.
    pub default_open: Option<bool>,
}

/// Header actions a section reports back; contents keep their own result.
#[derive(Clone, Copy, Default)]
pub struct SectionAction<T = ()> {
    pub reset: bool,
    pub tool: bool,
    pub trailing_tool: Option<T>,
}

#[derive(Clone, Copy)]
pub(in crate::editor) enum SectionLead {
    First,
    Following,
}

impl SectionLead {
    fn space(self, ui: &mut Ui) {
        ui.add_space(INSPECTOR_SECTION_GAP);
        if matches!(self, Self::Following) {
            ui.separator();
        }
    }
}

/// Owns alignment and spacing between groups in an inspector section.
pub(in crate::editor) struct SectionBody<'a> {
    ui: &'a mut Ui,
    title_inset: i8,
    after_controls: bool,
}

impl SectionBody<'_> {
    /// Keep related rows in one group. Separate calls start distinct groups.
    pub fn controls<R>(&mut self, draw: impl FnOnce(&mut Ui) -> R) -> R {
        self.control_group(0, draw)
    }

    pub fn lead_action<R>(&mut self, draw: impl FnOnce(&mut Ui) -> R) -> R {
        self.control_group(LEAD_ACTION_INSET, draw)
    }

    fn control_group<R>(&mut self, inset: i8, draw: impl FnOnce(&mut Ui) -> R) -> R {
        if self.after_controls {
            self.ui.add_space(CONTROL_GROUP_GAP);
        }
        self.after_controls = true;
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: self.title_inset,
                right: 0,
                top: inset,
                bottom: inset,
            })
            .show(self.ui, draw)
            .inner
    }

    /// Use the shared label, track and value columns at their full width.
    pub fn parameters<R>(&mut self, draw: impl FnOnce(&mut Ui) -> R) -> R {
        if self.after_controls {
            self.ui.add_space(PARAMETER_GROUP_GAP);
            self.after_controls = false;
        }
        draw(self.ui)
    }

    /// Group child disclosures on a single inset, independent of standalone controls.
    pub fn subsections(&mut self, id: &str, draw: impl FnOnce(&mut Ui)) {
        self.after_controls = false;
        self.ui.indent(id, draw);
    }
}

pub fn section<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    header: SectionHeader<'_>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> (Option<R>, SectionAction) {
    section_with_lead(ui, id, title, header, SectionLead::Following, contents)
}

pub(in crate::editor) fn section_with_lead<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    header: SectionHeader<'_>,
    lead: SectionLead,
    contents: impl FnOnce(&mut Ui) -> R,
) -> (Option<R>, SectionAction) {
    section_mixed(ui, id, title, header, lead, |body| body.controls(contents))
}

pub(in crate::editor) fn section_parameters<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    header: SectionHeader<'_>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> (Option<R>, SectionAction) {
    section_mixed(ui, id, title, header, SectionLead::Following, |body| {
        body.parameters(contents)
    })
}

pub(in crate::editor) fn section_mixed<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    header: SectionHeader<'_>,
    lead: SectionLead,
    contents: impl FnOnce(&mut SectionBody<'_>) -> R,
) -> (Option<R>, SectionAction) {
    section_with_trailing_tools(ui, id, title, header, lead, &[], contents)
}

/// Additional trailing header tools report the caller's action, independent of expansion.
pub(in crate::editor) fn section_with_trailing_tools<R, T: Copy>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    header: SectionHeader<'_>,
    lead: SectionLead,
    tools: &[(SectionTool<'_>, T)],
    contents: impl FnOnce(&mut SectionBody<'_>) -> R,
) -> (Option<R>, SectionAction<T>) {
    let title_inset = disclosure_inset(header.default_open.is_some());
    section_impl(
        ui,
        id,
        title,
        header,
        SectionPresentation::Inspector(lead),
        tools,
        |ui| {
            contents(&mut SectionBody {
                ui,
                title_inset,
                after_controls: false,
            })
        },
    )
}

fn disclosure_inset(disclosure: bool) -> i8 {
    if disclosure { DISCLOSURE_GUTTER } else { 0 }
}

/// Compact dialog disclosure; expansion remains session state, not inspector preferences.
pub fn dialog_disclosure<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    section_impl::<_, ()>(
        ui,
        id,
        title,
        SectionHeader {
            summary: "",
            changed: false,
            reset: None,
            tool: None,
            default_open: Some(false),
        },
        SectionPresentation::Dialog,
        &[],
        contents,
    )
    .0
}

/// A section disclosure with caller-owned visibility and room for trailing header controls.
pub fn section_disclosure(ui: &mut Ui, title: &str, open: &mut bool, width: f32) -> egui::Response {
    let response = section_heading(
        ui,
        title,
        Some(*open),
        false,
        egui::vec2(width, CONTROL_HEIGHT),
        true,
    );
    if response.clicked() {
        *open = !*open;
    }
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_expanded(*open));
    response
}

fn section_heading(
    ui: &mut Ui,
    title: &str,
    open: Option<bool>,
    changed: bool,
    size: egui::Vec2,
    inspector: bool,
) -> egui::Response {
    let text_color = if inspector {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let text = ui.painter().layout_no_wrap(
        title.into(),
        if inspector {
            egui::TextStyle::Button
        } else {
            egui::TextStyle::Body
        }
        .resolve(ui.style()),
        text_color,
    );
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let response = ui.interact(
        rect,
        ui.make_persistent_id("disclosure"),
        if open.is_some() {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if let Some(open) = open {
        if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
            let visuals = ui.style().interact(&response);
            ui.painter().rect(
                rect,
                4.,
                visuals.weak_bg_fill,
                visuals.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        let icon = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        icon.paint(
            ui,
            egui::Rect::from_center_size(
                rect.left_center() + egui::vec2(10., 0.),
                egui::vec2(16., 16.),
            ),
            if inspector {
                ui.style().interact(&response).fg_stroke
            } else {
                egui::Stroke::new(1.5, text_color)
            },
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::CollapsingHeader,
                response.enabled(),
                title,
            )
        });
    } else {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, response.enabled(), title)
        });
    }
    let left = rect.left() + f32::from(disclosure_inset(open.is_some()));
    let mut clip = rect;
    clip.max.x -= if changed { 12. } else { 0. };
    let truncated = text.size().x > clip.right() - left;
    ui.painter().with_clip_rect(clip).galley(
        egui::pos2(left, rect.center().y - text.size().y * 0.5),
        text,
        text_color,
    );
    if changed {
        ui.painter().circle_filled(
            rect.right_center() - egui::vec2(5., 0.),
            2.5,
            ui.visuals().selection.stroke.color,
        );
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description("Modified");
        });
    }
    if truncated {
        response.on_hover_text(title)
    } else {
        response
    }
}

const DIALOG_DISCLOSURE_HEIGHT: f32 = 22.;

#[derive(Clone, Copy)]
enum SectionPresentation {
    Inspector(SectionLead),
    Dialog,
}

fn section_impl<R, T: Copy>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    header: SectionHeader<'_>,
    presentation: SectionPresentation,
    trailing_tools: &[(SectionTool<'_>, T)],
    contents: impl FnOnce(&mut Ui) -> R,
) -> (Option<R>, SectionAction<T>) {
    let SectionHeader {
        summary,
        changed,
        reset: reset_enabled,
        tool,
        default_open,
    } = header;
    let inspector = matches!(presentation, SectionPresentation::Inspector(_));
    ui.push_id(id, |ui| {
        if let SectionPresentation::Inspector(lead) = presentation {
            lead.space(ui);
        }
        let state_id = ui.make_persistent_id("expanded");
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            state_id,
            default_open.unwrap_or(true),
        );
        if inspector
            && default_open.is_some()
            && let Some(open) = ui.ctx().data_mut(|data| {
                data.get_temp::<SectionExpansion>(egui::Id::new("inspector-expansion"))
                    .and_then(|sections| sections.0.get(id).copied())
            })
        {
            state.set_open(open);
        }
        let open = default_open.is_none() || state.is_open();
        let mut action = SectionAction {
            reset: false,
            tool: false,
            trailing_tool: None,
        };
        let draw_header = |ui: &mut Ui| {
            let text_color = if inspector {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().text_color()
            };
            let text = ui.painter().layout_no_wrap(
                title.into(),
                if inspector {
                    egui::TextStyle::Button
                } else {
                    egui::TextStyle::Body
                }
                .resolve(ui.style()),
                text_color,
            );
            let row_height = if inspector {
                INSPECTOR_ROW_HEIGHT
            } else {
                CONTROL_HEIGHT
            };
            let actions = usize::from(reset_enabled.is_some())
                + usize::from(tool.is_some())
                + trailing_tools.len();
            let action_width = actions as f32 * (row_height + ui.spacing().item_spacing.x);
            let width = if inspector {
                ui.available_width() - action_width
            } else {
                (text.size().x + 28.).min(ui.available_width())
            }
            .max(1.);
            let height = if inspector {
                INSPECTOR_ROW_HEIGHT
            } else {
                DIALOG_DISCLOSURE_HEIGHT
            };
            let response = section_heading(
                ui,
                title,
                default_open.map(|_| open),
                changed,
                egui::vec2(width, height),
                inspector,
            );

            if let Some(enabled) = reset_enabled {
                action.reset |= reset_button_at(ui, enabled, title, row_height).clicked();
            }
            if let Some(mut tool) = tool {
                tool.enabled &= inspector;
                action.tool = tool.show(ui, row_height).clicked();
            }
            for &(tool, command) in trailing_tools {
                if tool.show(ui, row_height).clicked() {
                    action.trailing_tool = Some(command);
                }
            }
            response
        };
        let header = if inspector {
            icons::row(ui, draw_header).inner
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), DIALOG_DISCLOSURE_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                draw_header,
            )
            .inner
        };
        if header.clicked() {
            state.toggle(ui);
            if !inspector {
                header.request_focus();
            }
        }
        state.store(ui.ctx());
        if inspector && default_open.is_some() {
            ui.ctx().data_mut(|data| {
                let key = egui::Id::new("inspector-expansion");
                if data.get_temp::<SectionExpansion>(key).is_some() {
                    data.get_temp_mut_or_default::<SectionExpansion>(key)
                        .0
                        .insert(id.into(), state.is_open());
                }
            });
        }
        let open = default_open.is_none() || state.is_open();
        if default_open.is_some() {
            ui.ctx()
                .accesskit_node_builder(header.id, |node| node.set_expanded(open));
        }
        let body = if open {
            ui.add_space(INSPECTOR_BODY_GAP);
            // A disclosure press steals numeric focus before its release toggles the section.
            // Disabled parameter snapshots absorb that pending commit without editing the grade.
            Some(
                ui.add_enabled_ui(!header.is_pointer_button_down_on(), contents)
                    .inner,
            )
        } else {
            if !summary.is_empty() {
                let summary = if changed {
                    format!("Adjusted · {summary}")
                } else {
                    summary.into()
                };
                ui.add(egui::Label::new(egui::RichText::new(&summary).small().weak()).truncate())
                    .on_hover_text(summary);
            }
            None
        };
        (body, action)
    })
    .inner
}

#[cfg(test)]
mod tests;
