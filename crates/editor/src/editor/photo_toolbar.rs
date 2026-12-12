//! Current-photo commands in the viewer bar, independent of the inspector tab.

use super::{
    Editor, UiContext, tool,
    ui::{self, ToolBar},
};

#[derive(Clone, Copy)]
pub(super) enum Action {
    TurnLeft,
    TurnRight,
    FlipHorizontal,
    FlipVertical,
    Crop,
    Dust,
    FindDust,
}

const GROUP_GAP: f32 = 6.;

#[derive(Clone, Copy)]
pub(super) enum Layout {
    Full,
    Compact,
}

impl Layout {
    pub(super) fn width(self) -> f32 {
        ToolBar::VIEWER.width(match self {
            Self::Full => 7,
            Self::Compact => 4,
        }) + GROUP_GAP
    }
}

const ORIENTATION_COMMANDS: [(Action, ui::Icon, &str, &str); 4] = [
    (
        Action::TurnLeft,
        ui::Icon::TurnLeft,
        "Turn left",
        "Turn the displayed photo 90° left.",
    ),
    (
        Action::TurnRight,
        ui::Icon::TurnRight,
        "Turn right",
        "Turn the displayed photo 90° right.",
    ),
    (
        Action::FlipHorizontal,
        ui::Icon::FlipHorizontal,
        "Flip horizontal",
        "Flip the displayed photo left/right.",
    ),
    (
        Action::FlipVertical,
        ui::Icon::FlipVertical,
        "Flip vertical",
        "Flip the displayed photo top/bottom.",
    ),
];

impl Editor {
    pub(super) fn photo_toolbar(&self, ui: &mut egui::Ui, layout: Layout) -> Option<Action> {
        use ui::ToolButton;
        use ui::icons::Icon;

        let cropping = self.cropping();
        let dusting = self.dusting();
        let finding_dust = self.finding_dust();
        let find_supported = self.find_dust_supported();
        let tool_active = self.tool_interacting();
        let ready = !self.interaction_blocked() && self.selected_area().is_some();
        let commands_enabled = ready && !tool_active && !self.picking();
        let tool_ready = self.tool_start_available() && self.selected_area().is_some();
        let crop_enabled = cropping || tool_ready;
        let dust_enabled = dusting || tool_ready && self.document.project.input.ready();
        let repairs_changed = self
            .document
            .visit
            .current_source
            .and_then(|source| self.dust_repairs(source))
            .is_some_and(|set| !set.repairs().is_empty());
        let mut action = None;

        ToolBar::VIEWER.show(ui, |ui| {
            match layout {
                Layout::Full => {
                    for (candidate, icon, name, help) in ORIENTATION_COMMANDS {
                        if ToolButton::command(icon, name, help)
                            .enabled(commands_enabled)
                            .show(ui)
                            .clicked()
                        {
                            action = Some(candidate);
                        }
                    }
                }
                Layout::Compact => {
                    let orientation = ToolButton::command(
                        Icon::TurnRight,
                        "Photo orientation",
                        "Turn or flip this photograph.",
                    )
                    .enabled(commands_enabled)
                    .show(ui);
                    egui::Popup::from_toggle_button_response(&orientation).show(|ui| {
                        for (candidate, _, name, _) in ORIENTATION_COMMANDS {
                            if ui
                                .add_enabled(commands_enabled, egui::Button::new(name))
                                .clicked()
                            {
                                action = Some(candidate);
                                ui.close();
                            }
                        }
                    });
                }
            }
            ui.add_space(GROUP_GAP);
            if ToolButton::tool(
                Icon::Crop,
                "Crop & straighten",
                if cropping {
                    "Exit crop without applying the draft."
                } else {
                    "Edit this photo's crop and straighten."
                },
                cropping,
            )
            .enabled(crop_enabled)
            .changed(self.photo_crop().is_some())
            .show(ui)
            .clicked()
            {
                action = Some(Action::Crop);
            }
            if ToolButton::tool(
                Icon::Dust,
                "Dust repair",
                if dusting {
                    "Finish dust cleanup."
                } else {
                    "Open continuing dust cleanup for this photo."
                },
                dusting,
            )
            .enabled(dust_enabled)
            .changed(repairs_changed)
            .show(ui)
            .clicked()
            {
                action = Some(Action::Dust);
            }
            let find = ToolButton::tool(
                Icon::FindDust,
                "Find dust",
                "Review dust suggestions on this negative.",
                finding_dust,
            )
            .enabled(finding_dust || tool_ready && find_supported)
            .show(ui);
            if find.clicked() {
                action = Some(Action::FindDust);
            } else if !find_supported {
                find.on_disabled_hover_text(
                    "For film negatives only. Use Dust repair on Digital photos.",
                );
            }
        });

        action
    }

    pub(super) fn apply_photo_action(&mut self, action: Action, cx: &UiContext<'_, Self>) {
        match action {
            Action::Crop => {
                if self.cropping() {
                    self.dispatch_tool(tool::Action::Dismiss, cx);
                } else {
                    self.begin_crop();
                }
            }
            Action::FindDust => {
                if self.finding_dust() {
                    self.dispatch_tool(tool::Action::Dismiss, cx);
                } else {
                    self.begin_find_dust(cx);
                }
            }
            Action::Dust => {
                if self.dusting() {
                    self.dispatch_tool(tool::Action::Dismiss, cx);
                } else {
                    self.begin_dust_cleanup();
                }
            }
            _ => {
                let result = self.edit_photo_geometry("Photo orientation", |orientation, _| {
                    match action {
                        Action::TurnLeft => orientation.turn_counterclockwise(),
                        Action::TurnRight => orientation.turn_clockwise(),
                        Action::FlipHorizontal => orientation.flip_horizontal ^= true,
                        Action::FlipVertical => orientation.flip_vertical ^= true,
                        _ => unreachable!(),
                    }
                    Ok(())
                });
                if let Err(error) = result {
                    self.status = format!("Photo orientation rejected: {error}");
                }
            }
        }
    }
}
