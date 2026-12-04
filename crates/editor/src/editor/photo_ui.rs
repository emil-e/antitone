use super::*;

pub(super) enum Action {
    TurnLeft,
    TurnRight,
    FlipHorizontal,
    FlipVertical,
    Crop,
    Dust,
    FindDust,
}

impl Editor {
    pub(super) fn photo_tool_shelf(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        use ui::icons::Icon;
        use ui::{ToolButton, ToolShelf};

        let cropping = self.cropping();
        let dusting = self.dusting();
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

        ToolShelf::show(ui, |ui| {
            for (candidate, button) in [
                (
                    Action::TurnLeft,
                    ToolButton::command(
                        Icon::TurnLeft,
                        "Turn left",
                        "Turn the displayed photo 90° left.",
                    ),
                ),
                (
                    Action::TurnRight,
                    ToolButton::command(
                        Icon::TurnRight,
                        "Turn right",
                        "Turn the displayed photo 90° right.",
                    ),
                ),
                (
                    Action::FlipHorizontal,
                    ToolButton::command(
                        Icon::FlipHorizontal,
                        "Flip horizontal",
                        "Flip the displayed photo left/right.",
                    ),
                ),
                (
                    Action::FlipVertical,
                    ToolButton::command(
                        Icon::FlipVertical,
                        "Flip vertical",
                        "Flip the displayed photo top/bottom.",
                    ),
                ),
            ] {
                if button.enabled(commands_enabled).show(ui).clicked() {
                    action = Some(candidate);
                }
            }
            ui.separator();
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
            if ToolButton::tool(
                Icon::FindDust,
                "Find dust",
                "Review dust suggestions on this photograph.",
                self.finding_dust(),
            )
            .enabled(self.finding_dust() || tool_ready && self.document.project.input.ready())
            .show(ui)
            .clicked()
            {
                action = Some(Action::FindDust);
            }
        });

        if let Some(action) = action {
            self.apply_photo_action(action, cx);
        }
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
                        Action::FlipHorizontal => orientation.flips.horizontal ^= true,
                        Action::FlipVertical => orientation.flips.vertical ^= true,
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
