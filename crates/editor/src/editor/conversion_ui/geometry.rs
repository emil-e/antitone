use super::super::{Editor, Error, Orientation, UiContext, auto_crop, ui};
use ui::{Icon, SectionHeader, ToolButton};

impl Editor {
    pub(super) fn scan_geometry_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        orientation: Orientation,
        can_auto_crop: bool,
    ) {
        let changed = !orientation.is_identity();
        ui::section(
            ui,
            "scan-geometry",
            "Scan geometry",
            SectionHeader {
                summary: if changed { "Orientation adjusted" } else { "" },
                changed,
                reset: None,
                tool: None,
                default_open: Some(false),
            },
            |ui| {
                self.scan_orientation_controls(ui, cx, changed);
                if can_auto_crop {
                    self.auto_crop_roll_control(ui, cx);
                }
            },
        );
    }

    fn scan_orientation_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        changed: bool,
    ) {
        let enabled = !self.interaction_blocked()
            && self.selected_area().is_some()
            && !self.tool_interacting()
            && !self.dialogs.is_open();
        ui::ToolBar::INSPECTOR.show(ui, |ui| {
            for (icon, name, help, action) in [
                (
                    Icon::TurnLeft,
                    "Turn scans left",
                    "Turn all scans 90° left.",
                    OrientationAction::Left,
                ),
                (
                    Icon::TurnRight,
                    "Turn scans right",
                    "Turn all scans 90° right.",
                    OrientationAction::Right,
                ),
                (
                    Icon::FlipHorizontal,
                    "Flip scans horizontally",
                    "Flip all scans left to right.",
                    OrientationAction::Horizontal,
                ),
                (
                    Icon::FlipVertical,
                    "Flip scans vertically",
                    "Flip all scans top to bottom.",
                    OrientationAction::Vertical,
                ),
                (
                    Icon::Reset,
                    "Reset scan orientation",
                    "Reset the shared scan orientation.",
                    OrientationAction::Reset,
                ),
            ] {
                if ToolButton::command(icon, name, help)
                    .enabled(enabled && (changed || !matches!(action, OrientationAction::Reset)))
                    .show(ui)
                    .clicked()
                {
                    self.apply_scan_orientation(action);
                }
            }
            if ToolButton::command(
                Icon::Wand,
                "Auto Orient roll",
                "Turn individual photos upright across the whole roll.",
            )
            .enabled(self.can_auto_orient())
            .show(ui)
            .clicked()
            {
                self.auto_orient_roll(cx);
            }
        });
    }

    fn auto_crop_roll_control(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let active = self
            .current_tool()
            .is_some_and(|tool| tool.is::<auto_crop::AutoCropTool>());
        let help = if active {
            "Exit roll Auto-crop without applying the proposals."
        } else {
            "Review proposed crops and straightening for the whole roll."
        };
        if ToolButton::tool(Icon::BatchCrop, "Auto-crop roll", help, active)
            .enabled(active || auto_crop::review_available(self))
            .show_inspector(ui, "Auto-crop roll…")
            .clicked()
        {
            if active {
                self.cancel_active_tool();
            } else {
                auto_crop::start_review(
                    self,
                    self.document.project.source_ids().collect(),
                    "Whole roll",
                    cx,
                );
            }
        }
    }

    fn apply_scan_orientation(&mut self, action: OrientationAction) {
        let result = (|| -> Result<(), Error> {
            let mut draft = self.edit_project("Scan orientation")?;
            draft.update(|project| {
                let orientation =
                    project
                        .input
                        .scan_orientation_mut()
                        .ok_or(Error::InvalidParameter(
                            "scan orientation requires Film input",
                        ))?;
                match action {
                    OrientationAction::Left => orientation.turn_counterclockwise(),
                    OrientationAction::Right => orientation.turn_clockwise(),
                    OrientationAction::Horizontal => orientation.flip_horizontal ^= true,
                    OrientationAction::Vertical => orientation.flip_vertical ^= true,
                    OrientationAction::Reset => *orientation = Orientation::default(),
                }
                Ok::<_, Error>(())
            })?;
            self.commit_project(draft)
        })();
        if let Err(error) = result {
            self.status = format!("Orientation rejected: {error}");
            return;
        }
        self.fit_photo_view();
    }
}

enum OrientationAction {
    Left,
    Right,
    Horizontal,
    Vertical,
    Reset,
}
