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
        ui::section_mixed(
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
            ui::SectionLead::Following,
            |body| {
                body.controls(|ui| self.scan_orientation_controls(ui, changed));
                body.controls(|ui| self.automatic_geometry_controls(ui, cx, can_auto_crop));
            },
        );
    }

    fn scan_orientation_controls(&mut self, ui: &mut egui::Ui, changed: bool) {
        let enabled = !self.interaction_blocked()
            && self.selected_area().is_some()
            && !self.tool_interacting()
            && !self.dialogs.is_open();
        ui::ToolBar::INSPECTOR.show(ui, |ui| {
            let mut command = |ui: &mut egui::Ui, icon, name, help, action| {
                let reset = matches!(action, OrientationAction::Reset);
                if ToolButton::command(icon, name, help)
                    .enabled(enabled && (!reset || changed))
                    .show(ui)
                    .clicked()
                {
                    self.apply_scan_orientation(action);
                }
            };
            command(
                ui,
                Icon::TurnLeft,
                "Turn scans left",
                "Turn all scans 90° left.",
                OrientationAction::Left,
            );
            command(
                ui,
                Icon::TurnRight,
                "Turn scans right",
                "Turn all scans 90° right.",
                OrientationAction::Right,
            );
            ui::ToolBar::separator(ui);
            command(
                ui,
                Icon::FlipHorizontal,
                "Flip scans horizontally",
                "Flip all scans left to right.",
                OrientationAction::Horizontal,
            );
            command(
                ui,
                Icon::FlipVertical,
                "Flip scans vertically",
                "Flip all scans top to bottom.",
                OrientationAction::Vertical,
            );
            ui::ToolBar::separator(ui);
            command(
                ui,
                Icon::Reset,
                "Reset scan orientation",
                "Reset the shared scan orientation.",
                OrientationAction::Reset,
            );
        });
    }

    fn automatic_geometry_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        can_auto_crop: bool,
    ) {
        let orient = ToolButton::command(
            Icon::Wand,
            "Auto-orient roll",
            "Turn individual photos upright across the whole roll.",
        )
        .enabled(self.can_auto_orient());
        let active = self
            .current_tool()
            .is_some_and(|tool| tool.is::<auto_crop::AutoCropTool>());
        let help = if active {
            "Exit roll Auto-crop without applying the proposals."
        } else {
            "Review proposed crops and straightening for the whole roll."
        };
        let crop = ToolButton::tool(Icon::BatchCrop, "Auto-crop roll", help, active)
            .enabled(active || auto_crop::review_available(self));
        let (orient, crop) = if can_auto_crop {
            let [turn, frame] = ToolButton::inspector_pair(
                ui,
                [(orient, "Auto-orient roll"), (crop, "Auto-crop roll…")],
            );
            (turn.clicked(), frame.clicked())
        } else {
            (orient.show(ui).clicked(), false)
        };
        if orient {
            self.auto_orient_roll(cx);
        } else if crop {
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
