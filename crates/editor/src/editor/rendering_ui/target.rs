use super::{CONTROL_LABEL, RenderingPanel};
use crate::{
    editor::ui::{self, SectionHeader},
    rendering::OutputTarget,
};

impl RenderingPanel {
    pub(super) fn preview_target_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        let Ok(project) = self.writer.reader().effective() else {
            return;
        };
        let target = project.rendering.display_target;
        let changed = target != OutputTarget::DisplayP3;
        let target_name = |target: OutputTarget| match target {
            OutputTarget::Srgb => "sRGB",
            OutputTarget::DisplayP3 => "Display P3",
            _ => "Rec.2020 HDR",
        };
        let summary = format!("{} · {} nit", target_name(target), target.peak_nits());
        let (_, action) = ui::section(
            ui,
            "rendering-target",
            "Target",
            SectionHeader {
                summary: &summary,
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            |ui| {
                let mut selected = target;
                ui::inspector_dropdown(
                    ui,
                    "rendering-target",
                    "Target",
                    target_name(target),
                    |ui| {
                        for choice in [
                            OutputTarget::DisplayP3,
                            OutputTarget::Srgb,
                            OutputTarget::Rec2020_1000,
                        ] {
                            let active = if choice.is_hdr() {
                                target.is_hdr()
                            } else {
                                target == choice
                            };
                            if ui.selectable_label(active, target_name(choice)).clicked() && !active
                            {
                                selected = choice;
                            }
                        }
                    },
                )
                .response
                .on_hover_text("Output colour space, not the monitor profile.");
                if target.is_hdr() {
                    ui::labelled_inspector_dropdown(
                        ui,
                        "rendering-peak",
                        "Target peak",
                        &format!("{} nit", target.peak_nits()),
                        |ui| {
                            for choice in OutputTarget::HDR {
                                ui.selectable_value(
                                    &mut selected,
                                    choice,
                                    format!("{} nit", choice.peak_nits()),
                                );
                            }
                        },
                    );
                }
                if selected != target {
                    self.set_preview_target(
                        pass,
                        ui::ControlResponse::action(ui.make_persistent_id("target"), true),
                        selected,
                    );
                }
            },
        );
        if action.reset {
            self.set_preview_target(
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("reset-target"), true),
                OutputTarget::DisplayP3,
            );
        }
    }

    fn set_preview_target(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        target: OutputTarget,
    ) {
        pass.project_control(&self.writer, response, CONTROL_LABEL, None, |project| {
            project.rendering.display_target = target;
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photographic::stages::{grain, halation};

    #[test]
    fn target_edit_neither_requires_a_camera_nor_checks_texture() {
        let mut editor = crate::editor::tests::fixture();
        assert!(editor.document.accepted().project.sources.is_empty());
        // Inject invalid settings so a texture check would reject the target edit.
        {
            let rendering = &mut editor.document.fixture().project.rendering;
            rendering.grain.enabled = true;
            rendering.grain.size = grain::MAX_SIZE + 1.;
            rendering.halation.enabled = true;
            rendering.halation.size = halation::MAX_SIZE + 1.;
        }
        let mut expected = editor.document.accepted().project.rendering.clone();
        expected.display_target = OutputTarget::Srgb;

        editor.document.rendering.set_preview_target(
            &editor.test_pass(),
            ui::ControlResponse::action(egui::Id::new("target"), true),
            OutputTarget::Srgb,
        );

        assert_eq!(editor.document.accepted().project.rendering, expected);
        assert!(!editor.editing());
        assert_eq!(
            editor.history_label(crate::editor::history::Direction::Undo),
            Some("Rendering settings")
        );
    }
}
