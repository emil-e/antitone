use super::{
    CONTROL_HEIGHT, INSPECTOR_ROW_HEIGHT, InspectorAction, TextAction, feedback,
    icons::{self, Icon},
    inspector::INSPECTOR_BODY_GAP,
    instrument_label,
};
use egui::{Color32, Response, Ui, Vec2};

pub(in crate::editor) fn active_tool_fill(ui: &Ui) -> Color32 {
    ui.visuals().selection.bg_fill.linear_multiply(0.15)
}

const TOOL_ICON_SIZE: f32 = 16.;
const DRAWER_ACCENT: i8 = 2;
const DRAWER_INSET: i8 = 10;
const TOOL_ACTION_SPACE: f32 = 8.;
const TOOL_TRAILING_SPACE: f32 = 6.;
const TOOL_CONTROL_PADDING: i8 = 8;

/// Tool-row metrics shared by the space reservation and by the actual controls.
#[derive(Clone, Copy)]
pub(in crate::editor) struct ToolBar {
    height: f32,
}

impl ToolBar {
    pub(in crate::editor) const INSPECTOR: Self = Self {
        height: INSPECTOR_ROW_HEIGHT,
    };
    pub(in crate::editor) const VIEWER: Self = Self {
        height: CONTROL_HEIGHT,
    };
    pub(in crate::editor) const GAP: f32 = 4.;

    pub(in crate::editor) fn separator(ui: &mut Ui) {
        ui.add(egui::Separator::default().spacing(8.).shrink(Self::GAP));
    }

    pub(in crate::editor) const fn height(self) -> f32 {
        self.height
    }

    pub(in crate::editor) const fn width(self, buttons: usize) -> f32 {
        buttons as f32 * self.height + buttons.saturating_sub(1) as f32 * Self::GAP
    }

    pub(in crate::editor) fn show<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
        icons::row_at(ui, self.height, |ui| {
            ui.spacing_mut().item_spacing.x = Self::GAP;
            ui.spacing_mut().interact_size.y = self.height;
            contents(ui)
        })
        .inner
    }
}

#[derive(Clone, Copy)]
pub(in crate::editor) struct ToolButton<'a> {
    icon: Icon,
    name: &'a str,
    help: &'a str,
    enabled: bool,
    active: Option<bool>,
    changed: bool,
}

impl<'a> ToolButton<'a> {
    pub(in crate::editor) fn command(icon: Icon, name: &'a str, help: &'a str) -> Self {
        Self {
            icon,
            name,
            help,
            enabled: true,
            active: None,
            changed: false,
        }
    }

    pub(in crate::editor) fn tool(icon: Icon, name: &'a str, help: &'a str, active: bool) -> Self {
        Self {
            active: Some(active),
            ..Self::command(icon, name, help)
        }
    }

    pub(in crate::editor) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub(in crate::editor) fn changed(mut self, changed: bool) -> Self {
        self.changed = changed;
        self
    }

    pub(in crate::editor) fn show(self, ui: &mut Ui) -> Response {
        self.show_with(ui, |ui, size| {
            icons::button_at(ui, self.icon, self.enabled, self.name, self.help, size)
        })
    }

    /// Keep a pair of related commands equally legible at the inspector's minimum width.
    pub(in crate::editor) fn inspector_pair(
        ui: &mut Ui,
        actions: [(Self, &str); 2],
    ) -> [Response; 2] {
        icons::row_at(ui, InspectorAction::PAIR_HEIGHT, |ui| {
            let width = ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5).floor();
            // Put any fractional remainder between the buttons, not on the right rail.
            ui.spacing_mut().item_spacing.x = ui.available_width() - 2. * width;
            let show_icons = actions
                .iter()
                .all(|(_, label)| InspectorAction::paired_width(ui, label) <= width);
            actions.map(|(button, label)| {
                button.show_with(ui, |ui, _| {
                    InspectorAction::new(label, button.help)
                        .with_icon(button.icon, button.name)
                        .enabled(button.enabled)
                        .show_paired(ui, width, show_icons)
                })
            })
        })
        .inner
    }

    fn show_with(self, ui: &mut Ui, button: impl FnOnce(&mut Ui, f32) -> Response) -> Response {
        let response = ui
            .scope(|ui| {
                if self.active == Some(true) {
                    let color = ui.visuals().selection.stroke.color;
                    let widgets = &mut ui.visuals_mut().widgets;
                    for state in [
                        &mut widgets.inactive,
                        &mut widgets.hovered,
                        &mut widgets.active,
                    ] {
                        state.fg_stroke.color = color;
                    }
                }
                button(ui, ui.spacing().interact_size.y)
            })
            .inner;
        if self.active == Some(true) {
            ui.painter().rect_stroke(
                response.rect.shrink(1.),
                4.,
                egui::Stroke::new(1., ui.visuals().selection.stroke.color),
                egui::StrokeKind::Inside,
            );
        } else if self.changed {
            ui.painter().circle_filled(
                response.rect.right_top() + egui::vec2(-4., 4.),
                2.5,
                ui.visuals().selection.stroke.color,
            );
        }
        if self.active.is_some() || self.changed {
            ui.ctx().accesskit_node_builder(response.id, |node| {
                if let Some(active) = self.active {
                    node.set_selected(active);
                    node.set_toggled(if active {
                        egui::accesskit::Toggled::True
                    } else {
                        egui::accesskit::Toggled::False
                    });
                }
                if self.changed {
                    node.set_description("Modified");
                }
            });
        }
        response
    }
}

#[derive(Clone, Copy)]
pub(in crate::editor) struct ToolIdentity<'a> {
    pub(in crate::editor) icon: Icon,
    pub(in crate::editor) title: &'a str,
}

impl ToolIdentity<'_> {
    fn icon_warned(self, ui: &mut Ui, busy: bool, warning: Option<&str>) {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::splat(TOOL_ICON_SIZE), egui::Sense::hover());
        if busy {
            ui.put(rect, egui::Spinner::new().size(TOOL_ICON_SIZE));
        } else if let Some(reason) = warning {
            feedback::warning_icon(ui, response, "Tool warning", reason);
        } else {
            self.icon.paint(ui, rect, ui.visuals().selection.stroke);
        }
    }

    fn viewer_title(self) -> egui::RichText {
        instrument_label(self.title, 12.).strong()
    }
}

/// Active-tool controls shared by the docked drawer and fullscreen viewer.
#[derive(Clone, Copy)]
pub(in crate::editor) struct ToolGroup<'a> {
    pub(in crate::editor) identity: ToolIdentity<'a>,
    pub(in crate::editor) busy: bool,
    pub(in crate::editor) cancel_enabled: bool,
    pub(in crate::editor) apply_enabled: bool,
}

pub(in crate::editor) struct RoleActions {
    pub(in crate::editor) dismiss: Response,
    pub(in crate::editor) primary: Option<Response>,
}

fn tool_title_width(ui: &Ui, title: egui::RichText) -> f32 {
    egui::WidgetText::into_galley(
        title.into(),
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    )
    .size()
    .x
}

fn tool_identity_badge(
    ui: &mut Ui,
    identity: ToolIdentity<'_>,
    busy: bool,
    warning: Option<&str>,
    title_slot: f32,
) {
    let label = egui::Frame::NONE
        .fill(active_tool_fill(ui))
        .corner_radius(ui.visuals().widgets.inactive.corner_radius)
        .inner_margin(egui::Margin::symmetric(TOOL_CONTROL_PADDING, 0))
        .show(ui, |ui| {
            let gap = ui.spacing().item_spacing.x.min(title_slot);
            let title_width = title_slot - gap;
            ui.spacing_mut().item_spacing.x = gap;
            ui.set_min_height(CONTROL_HEIGHT);
            identity.icon_warned(ui, busy, warning);
            ui.allocate_ui_with_layout(
                egui::vec2(title_width, CONTROL_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(title_width);
                    ui.add(egui::Label::new(identity.viewer_title()).truncate())
                },
            )
            .inner
        })
        .inner;
    describe_tool(&label, identity, busy);
}

fn describe_tool(label: &Response, identity: ToolIdentity<'_>, busy: bool) {
    label.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Label,
            label.enabled(),
            format!(
                "Active tool: {}{}",
                identity.title,
                if busy { " · Working" } else { "" }
            ),
        )
    });
}

fn drawer_accent(painter: &egui::Painter, rect: egui::Rect, accent: Color32) {
    painter.rect_filled(
        egui::Rect::from_min_size(
            rect.min,
            egui::vec2(f32::from(DRAWER_ACCENT), rect.height()),
        ),
        0.,
        accent,
    );
}

fn drawer_surface(right: i8) -> egui::Frame {
    egui::Frame::NONE.inner_margin(egui::Margin {
        left: DRAWER_ACCENT + DRAWER_INSET,
        right,
        top: TOOL_CONTROL_PADDING,
        bottom: TOOL_CONTROL_PADDING,
    })
}

pub(in crate::editor) fn drawer_body<R>(
    ui: &mut Ui,
    panel_painter: &egui::Painter,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    // Match the fixed header's width behind the scrollbar gutter without widening
    // the scrolling controls or painting over the pinned header.
    let bounds = egui::Rect::from_x_y_ranges(
        panel_painter.clip_rect().x_range(),
        ui.clip_rect().y_range(),
    );
    let painter = panel_painter.with_clip_rect(bounds);
    let background = painter.add(egui::Shape::Noop);
    // The scrolling body already reserves the scrollbar gutter on the right.
    let mut frame = drawer_surface(TOOL_CONTROL_PADDING / 2).begin(ui);
    let drawer = &mut frame.content_ui;
    let result = contents(drawer);
    if drawer.min_rect().height() > 0. {
        drawer.set_min_width(drawer.max_rect().width());
        let mut rect = frame.end(ui).rect;
        rect.max.x = bounds.right();
        painter.set(
            background,
            egui::Shape::rect_filled(rect, 0., active_tool_fill(ui)),
        );
        drawer_accent(&painter, rect, ui.visuals().selection.stroke.color);
    }
    result
}

pub(super) fn tool_warning(ui: &mut Ui, reason: &str) {
    ui.add_space(INSPECTOR_BODY_GAP);
    ui.add(
        egui::Label::new(
            egui::RichText::new(reason)
                .small()
                .color(ui.visuals().warn_fg_color),
        )
        .halign(egui::Align::Min)
        .wrap(),
    );
}

impl ToolGroup<'_> {
    pub(in crate::editor) fn drawer_actions(
        self,
        ui: &mut Ui,
        primary: Option<&str>,
        dismiss: &'static str,
        warning: Option<&str>,
    ) -> RoleActions {
        let accent = ui.visuals().selection.stroke.color;
        let fill = ui.visuals().panel_fill.lerp_to_gamma(accent, 0.2);
        let header = drawer_surface(DRAWER_INSET).fill(fill).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let title = super::instrument_readout(self.identity.title, 15.).strong();
            let title_slot =
                INSPECTOR_ROW_HEIGHT + TOOL_ACTION_SPACE + tool_title_width(ui, title.clone());
            let layout = |padding: f32, gap: f32| {
                let dismiss = self
                    .dismiss(dismiss, primary.is_some())
                    .horizontal_padding(padding);
                let primary = primary.map(|label| self.apply(label).horizontal_padding(padding));
                let width = dismiss.width(ui)
                    + primary.as_ref().map_or(0., |action| action.width(ui) + gap);
                let available = (ui.available_width() - width - gap).max(0.);
                (dismiss, primary, available, gap)
            };
            // Keep a single row when tighter button padding leaves room for the full title.
            let regular @ (_, _, available, _) =
                layout(f32::from(TOOL_CONTROL_PADDING), TOOL_TRAILING_SPACE);
            let (dismiss, primary, available, gap) = if available >= title_slot {
                regular
            } else {
                layout(5., ToolBar::GAP)
            };
            // In a short inspector another header row can push a thumbnail's
            // checkbox out of view. Yield the decorative badge before wrapping.
            let show_badge = available >= title_slot;
            ui.spacing_mut().item_spacing.x = gap;
            let actions = icons::row(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(available, CONTROL_HEIGHT),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(available);
                        if show_badge {
                            ui.spacing_mut().item_spacing.x = TOOL_ACTION_SPACE;
                        }
                        if self.busy || warning.is_some() {
                            let inset = if show_badge {
                                (INSPECTOR_ROW_HEIGHT - TOOL_ICON_SIZE) * 0.5
                            } else {
                                0.
                            };
                            ui.add_space(inset);
                            self.identity.icon_warned(ui, self.busy, warning);
                            ui.add_space(inset);
                        } else if show_badge {
                            let (badge, _) = ui.allocate_exact_size(
                                Vec2::splat(INSPECTOR_ROW_HEIGHT),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(badge, 3., accent);
                            self.identity
                                .icon
                                .paint_control(ui, badge, ui.visuals().panel_fill);
                        }
                        let label = ui.add(egui::Label::new(title).wrap());
                        describe_tool(&label, self.identity, self.busy);
                    },
                );
                RoleActions {
                    dismiss: dismiss.show_in_drawer(ui),
                    primary: primary.map(|action| action.show_in_drawer(ui)),
                }
            })
            .inner;
            if let Some(reason) = warning {
                tool_warning(ui, reason);
            }
            actions
        });
        drawer_accent(ui.painter(), header.response.rect, accent);
        header.inner
    }

    fn apply(self, label: &str) -> TextAction<'_> {
        TextAction::new(label)
            .enabled(self.apply_enabled)
            .primary()
            .toolbar(0.)
            .horizontal_padding(f32::from(TOOL_CONTROL_PADDING))
            .help("Apply (Enter).")
    }

    fn dismiss(self, label: &'static str, has_primary: bool) -> TextAction<'static> {
        let dismiss = TextAction::new(label)
            .enabled(self.cancel_enabled)
            .toolbar(0.)
            .horizontal_padding(f32::from(TOOL_CONTROL_PADDING));
        if has_primary {
            dismiss
        } else {
            dismiss.primary()
        }
    }

    pub(in crate::editor) fn width_actions(
        self,
        ui: &Ui,
        primary: Option<&str>,
        dismiss: &'static str,
    ) -> f32 {
        self.minimum_width_actions(ui, primary, dismiss)
            + self.natural_title_slot(ui)
            + TOOL_ACTION_SPACE
            + TOOL_TRAILING_SPACE
    }

    fn natural_title_slot(self, ui: &Ui) -> f32 {
        ui.spacing().item_spacing.x + tool_title_width(ui, self.identity.viewer_title())
    }

    pub(in crate::editor) fn minimum_width_actions(
        self,
        ui: &Ui,
        primary: Option<&str>,
        dismiss: &'static str,
    ) -> f32 {
        TOOL_ICON_SIZE
            + self.dismiss(dismiss, primary.is_some()).width(ui)
            + primary.map_or(0., |label| self.apply(label).width(ui))
            + (if primary.is_some() { 2. } else { 1. }) * ui.spacing().item_spacing.x
            + 2. * f32::from(TOOL_CONTROL_PADDING)
    }

    pub(in crate::editor) fn show_actions(
        self,
        ui: &mut Ui,
        primary: Option<&str>,
        dismiss: &'static str,
        warning: Option<&str>,
    ) -> egui::InnerResponse<RoleActions> {
        let fixed = self.minimum_width_actions(ui, primary, dismiss);
        let flexible = (ui.available_width() - fixed).max(0.);
        // Elide the title and yield surrounding whitespace before squeezing any control.
        let trailing = flexible.min(TOOL_TRAILING_SPACE);
        let action_space = (flexible - trailing).min(TOOL_ACTION_SPACE);
        let title_slot = self
            .natural_title_slot(ui)
            .min(flexible - trailing - action_space);
        let width = fixed + title_slot + action_space + trailing;
        ui.allocate_ui_with_layout(
            egui::vec2(width, CONTROL_HEIGHT),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(width);
                tool_identity_badge(ui, self.identity, self.busy, warning, title_slot);
                ui.add_space(action_space);
                RoleActions {
                    dismiss: self.dismiss(dismiss, primary.is_some()).show(ui),
                    primary: primary.map(|label| self.apply(label).show(ui)),
                }
            },
        )
    }
}

#[cfg(test)]
mod tests;
