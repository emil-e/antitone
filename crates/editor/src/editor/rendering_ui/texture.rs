use super::{CONTROL_LABEL, RenderingPanel};
use crate::editor::ui::{self, SectionHeader};
use crate::photographic::stages::{
    grain::{self, GrainPreset, GrainSettings},
    halation::{self, HalationSettings},
};

impl RenderingPanel {
    pub(super) fn film_texture_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        ui::section_mixed(
            ui,
            "film-texture",
            "Film texture",
            SectionHeader {
                summary: "",
                changed: false,
                reset: None,
                tool: None,
                default_open: Some(true),
            },
            ui::SectionLead::First,
            |body| {
                body.controls(|ui| self.grain_preset_controls(ui, pass));
                body.subsections("film-controls", |ui| {
                    self.grain_controls(ui, pass);
                    self.halation_controls(ui, pass);
                });
            },
        );
    }

    fn grain_preset_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        let Ok(project) = self.writer.reader().effective() else {
            return;
        };
        let current = [GrainPreset::ThirtyFiveMm, GrainPreset::MediumFormat]
            .into_iter()
            .find(|preset| preset.matches(project.rendering.grain, project.rendering.halation));
        let label = current.map_or("Custom", GrainPreset::label);
        let mut selected = None;
        ui::inspector_dropdown(ui, "grain-preset", "Preset", label, |ui| {
            for preset in [GrainPreset::ThirtyFiveMm, GrainPreset::MediumFormat] {
                if ui
                    .selectable_label(Some(preset) == current, preset.label())
                    .clicked()
                {
                    selected = Some(preset);
                }
            }
        });
        if let Some(preset) = selected {
            self.apply_texture_preset(
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("grain-preset"), true),
                preset,
            );
        }
    }

    fn apply_texture_preset(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        preset: GrainPreset,
    ) {
        pass.project_control(&self.writer, response, CONTROL_LABEL, None, |project| {
            let rendering = &mut project.rendering;
            rendering.grain = GrainSettings {
                enabled: rendering.grain.enabled,
                ..preset.settings()
            };
            rendering.halation = HalationSettings {
                enabled: rendering.halation.enabled,
                ..preset.halation()
            };
            Ok(())
        });
    }

    fn halation_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        let Ok(project) = self.writer.reader().effective() else {
            return;
        };
        let mut settings = project.rendering.halation;
        let changed = settings != halation::HalationSettings::default();
        let summary = if settings.active() {
            format!("{:.3}%", settings.size)
        } else {
            "Off".to_owned()
        };
        let (_, action) = ui::section_mixed(
            ui,
            "halation",
            "Halation",
            ui::SectionHeader {
                summary: &summary,
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            ui::SectionLead::Following,
            |body| {
                body.controls(|ui| {
                    let enabled = ui.checkbox(&mut settings.enabled, "Enable halation");
                    self.halation_control(
                        pass,
                        ui::ControlResponse::discrete(&enabled),
                        |halation| halation.enabled = settings.enabled,
                    );
                });
                body.parameters(|ui| {
                    let response = ui::ParameterRow::new(
                        "halation-strength",
                        "Strength",
                        0.0..=halation::MAX_STRENGTH,
                    )
                    .default_value(halation::DEFAULT_STRENGTH)
                    .help("Redistribute positive light into a warm halo; 0 leaves the image unchanged.")
                    .show(ui, &mut settings.strength)
                    .edit;
                    self.halation_control(pass, response, |halation| {
                        halation.strength = settings.strength
                    });
                    let response = ui::ParameterRow::new(
                        "halation-size",
                        "Core size",
                        halation::MIN_SIZE..=halation::MAX_SIZE,
                    )
                    .default_value(halation::DEFAULT_SIZE)
                    .slider_range(halation::MIN_SIZE..=0.21)
                    .step(0.001)
                    .decimals(3)
                    .unit("%")
                    .help("Core width as a percentage of the cropped frame's shorter side.")
                    .slider_help("Slider: 0.01–0.21%; type larger sizes up to 0.50%.")
                    .show(ui, &mut settings.size)
                    .edit;
                    self.halation_control(pass, response, |halation| halation.size = settings.size);
                });
            },
        );
        if action.reset {
            self.halation_control(
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("reset-halation"), true),
                |halation| *halation = Default::default(),
            );
        }
    }

    fn halation_control(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut HalationSettings),
    ) {
        pass.project_control(&self.writer, response, CONTROL_LABEL, None, |project| {
            let halation = &mut project.rendering.halation;
            write(halation);
            halation.validate()
        });
    }

    fn grain_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        let Ok(project) = self.writer.reader().effective() else {
            return;
        };
        let mut settings = project.rendering.grain;
        let changed = settings != GrainSettings::default();
        let summary = if settings.enabled {
            format!("{:.3}% · a {:.3}", settings.size, settings.amount)
        } else {
            "Off".to_owned()
        };
        let (_, action) = ui::section_mixed(
            ui,
            "grain",
            "Grain",
            ui::SectionHeader {
                summary: &summary,
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            ui::SectionLead::Following,
            |body| {
                body.controls(|ui| {
                    let enabled = ui.checkbox(&mut settings.enabled, "Enable");
                    self.grain_control(pass, ui::ControlResponse::discrete(&enabled), |grain| {
                        grain.enabled = settings.enabled
                    });
                });
                body.parameters(|ui| {
                    let response = ui::ParameterRow::new(
                        "grain-amount",
                        "Amount",
                        grain::MIN_AMOUNT..=grain::MAX_AMOUNT,
                    )
                    .default_value(grain::DEFAULT_AMOUNT)
                    .step(0.001)
                    .decimals(3)
                    .help("Grain contrast before pixel averaging; 0 removes grain.")
                    .show(ui, &mut settings.amount)
                    .edit;
                    self.grain_control(pass, response, |grain| grain.amount = settings.amount);
                    let response = ui::ParameterRow::new(
                        "grain-size",
                        "Size",
                        grain::MIN_SIZE..=grain::MAX_SIZE,
                    )
                    .default_value(grain::DEFAULT_SIZE)
                    .step(0.001)
                    .decimals(3)
                    .unit("%")
                    .help("Scale grain and image softness together in fixed crop-relative units.")
                    .show(ui, &mut settings.size)
                    .edit;
                    self.grain_control(pass, response, |grain| {
                        *grain = grain.resized(settings.size)
                    });
                    let response = ui::ParameterRow::new(
                        "grain-colour",
                        "Colour",
                        grain::MIN_COLOUR..=grain::MAX_COLOUR,
                    )
                    .default_value(grain::DEFAULT_COLOUR)
                    .help(
                        "0 is monochrome; 0.5 matches the reference colour grain; 1 increases chroma.",
                    )
                    .show(ui, &mut settings.colour)
                    .edit;
                    self.grain_control(pass, response, |grain| grain.colour = settings.colour);
                });
            },
        );
        if action.reset {
            self.grain_control(
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("reset-grain"), true),
                |grain| *grain = Default::default(),
            );
        }
    }

    fn grain_control(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut GrainSettings),
    ) {
        pass.project_control(&self.writer, response, CONTROL_LABEL, None, |project| {
            let grain = &mut project.rendering.grain;
            write(grain);
            grain.validate()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(id: &str) -> ui::ControlResponse {
        ui::ControlResponse::action(egui::Id::new(id), true)
    }

    #[test]
    fn grain_edits_check_the_resized_image_sigma_without_checking_halation() {
        let mut editor = crate::editor::tests::fixture();
        {
            let rendering = &mut editor.document.fixture().project.rendering;
            rendering.halation.enabled = true;
            rendering.halation.size = halation::MAX_SIZE + 1.;
            // The size control scales both independently saved lengths. A valid Size
            // can still push the computed image sigma out of range.
            rendering.grain.enabled = true;
            rendering.grain.size = 0.02;
            rendering.grain.image_sigma = 0.04;
        }

        editor
            .document
            .rendering
            .grain_control(&editor.test_pass(), response("amount"), |grain| {
                grain.amount = 0.12
            });
        assert_eq!(
            editor.document.accepted().project.rendering.grain.amount,
            0.12
        );

        let accepted = editor.document.accepted().project.clone();
        editor
            .document
            .rendering
            .grain_control(&editor.test_pass(), response("size"), |grain| {
                *grain = grain.resized(grain::MAX_SIZE);
            });
        assert_eq!(editor.document.accepted().project, accepted);
        assert!(editor.status.get().contains("image sigma"));
        assert!(!editor.editing());
    }

    #[test]
    fn halation_edits_check_halation_without_checking_grain() {
        let mut editor = crate::editor::tests::fixture();
        {
            let grain = &mut editor.document.fixture().project.rendering.grain;
            grain.enabled = true;
            grain.image_sigma = grain::MAX_SIZE + 1.;
        }

        editor.document.rendering.halation_control(
            &editor.test_pass(),
            response("strength"),
            |halation| halation.strength = 0.25,
        );
        assert_eq!(
            editor
                .document
                .accepted()
                .project
                .rendering
                .halation
                .strength,
            0.25
        );

        let accepted = editor.document.accepted().project.clone();
        editor.document.rendering.halation_control(
            &editor.test_pass(),
            response("invalid"),
            |halation| halation.size = f64::NAN,
        );
        assert_eq!(editor.document.accepted().project, accepted);
        assert!(editor.status.get().contains("halation size"));
        assert!(!editor.editing());
    }
}
