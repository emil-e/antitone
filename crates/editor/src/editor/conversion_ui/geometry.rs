use super::Negative;
use crate::{Error, editor::ui, geometry::Orientation};
use ui::{Icon, SectionHeader, ToolButton};

impl Negative {
    pub(super) fn scan_geometry_controls(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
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
                body.controls(|ui| self.scan_orientation_controls(ui, pass, changed));
                body.controls(|ui| self.automatic_geometry_controls(ui, pass, can_auto_crop));
            },
        );
    }

    fn scan_orientation_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>, changed: bool) {
        let enabled = !pass.input.is_blocked()
            && self.viewer.current().area().is_some()
            && self.tools.vacant();
        ui::ToolBar::INSPECTOR.show(ui, |ui| {
            let command = |ui: &mut egui::Ui, icon, name, help, action| {
                let reset = matches!(action, OrientationAction::Reset);
                if ToolButton::command(icon, name, help)
                    .enabled(enabled && (!reset || changed))
                    .show(ui)
                    .clicked()
                {
                    self.apply_scan_orientation(pass, action);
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
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        can_auto_crop: bool,
    ) {
        let (Some(orienter), Some(cropper), Some(photos)) = (
            self.auto_orient.upgrade(),
            self.auto_crop.upgrade(),
            self.photos.upgrade(),
        ) else {
            return;
        };
        let orient = ToolButton::command(
            Icon::Wand,
            "Auto-orient roll",
            "Turn individual photos upright across the whole roll.",
        )
        .enabled(orienter.available(pass));
        let active = cropper.active();
        let help = if active {
            "Exit roll Auto-crop without applying the proposals."
        } else {
            "Review proposed crops and straightening for the whole roll."
        };
        let crop = ToolButton::tool(Icon::BatchCrop, "Auto-crop roll", help, active)
            .enabled(active || (!pass.input.is_blocked() && cropper.review_available()));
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
            orienter.start(photos.analysis_inputs(), &pass.cx);
        } else if crop {
            if active {
                photos.end_tool();
            } else if let Ok(document) = self.writer.reader().accepted() {
                let ids = document.project.source_ids().collect();
                photos.start_auto_crop(&cropper, ids, &pass.cx);
            }
        }
    }

    fn apply_scan_orientation(&self, pass: &ui::Pass<'_>, action: OrientationAction) {
        let result = (|| -> Result<(), Error> {
            let mut draft = self.writer.edit("Scan orientation")?;
            draft.try_update(|project| {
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
            self.writer.commit(draft)
        })();
        if let Err(error) = result {
            pass.cx.status(format!("Orientation rejected: {error}"));
            return;
        }
        self.viewer.current().fit();
    }
}

enum OrientationAction {
    Left,
    Right,
    Horizontal,
    Vertical,
    Reset,
}
