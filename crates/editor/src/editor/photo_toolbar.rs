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
    Repair,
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
    pub(super) fn repairing(&self) -> bool {
        self.document.visit().repair.active()
    }

    pub(super) fn begin_repair(&mut self) {
        let source = self.source_capture();
        let installed = self.document.visit_mut().repair.install(
            self.document.repair_selection.clone(),
            source,
            self.gpu.clone(),
            self.workspace_input.clone(),
        );
        if installed.is_some() {
            self.enter_tool_view();
            self.document.view().set_source(false);
        }
    }

    pub(super) fn photo_toolbar(&self, ui: &mut egui::Ui, layout: Layout) -> Option<Action> {
        use ui::ToolButton;
        use ui::icons::Icon;

        let cropping = self.cropping();
        let repairing = self.repairing();
        let finding_dust = self.finding_dust();
        let tool_active = self.has_hosted_tool();
        let ready = !self.interaction_blocked() && self.document.view().area().is_some();
        let commands_enabled = ready && !tool_active;
        let tool_ready = self.tool_start_available() && self.document.view().area().is_some();
        let crop_enabled = cropping || tool_ready;
        let document = self.document.accepted();
        let repair_enabled =
            repairing || self.tool_start_available() && self.document.visit().repair.available();
        let repairs_changed = self
            .document
            .view()
            .id()
            .and_then(|source| document.repairs(source))
            .is_some();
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
                    action = ui::command_menu(&orientation, egui::RectAlign::BOTTOM_START, |ui| {
                        ORIENTATION_COMMANDS
                            .into_iter()
                            .find_map(|(candidate, _, name, _)| {
                                ui.button(name).clicked().then_some(candidate)
                            })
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
            let repair = ToolButton::tool(
                Icon::Repair,
                "Repair",
                if repairing {
                    "Close Repair and keep completed repairs."
                } else {
                    "Repair: paint over a blemish or edit an existing repair."
                },
                repairing,
            )
            .enabled(repair_enabled)
            .changed(repairs_changed)
            .show(ui);
            let needs_calibration = document.project.input.is_negative()
                && !document.project.input.ready()
                && self.document.view().area().is_some();
            if repair.clicked() {
                action = Some(Action::Repair);
            } else if needs_calibration {
                repair.on_disabled_hover_text("Measure the film base before using Repair.");
            }
            let find = ToolButton::tool(
                Icon::FindDust,
                "Find dust",
                if finding_dust {
                    "Close Find dust without creating repairs."
                } else {
                    "Find dust and review suggestions on this negative."
                },
                finding_dust,
            )
            .enabled(finding_dust || self.can_start_find_dust())
            .show(ui);
            if find.clicked() {
                action = Some(Action::FindDust);
            } else if !self.find_dust_supported() {
                find.on_disabled_hover_text(
                    "Find dust is for film negatives. Use Repair to paint over blemishes.",
                );
            } else if needs_calibration {
                find.on_disabled_hover_text("Measure the film base before using Find dust.");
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
            Action::Repair => {
                if self.repairing() {
                    self.dispatch_tool(tool::Action::Dismiss, cx);
                } else {
                    self.begin_repair();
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
                    self.status
                        .set(format!("Photo orientation rejected: {error}"));
                }
            }
        }
    }
}
