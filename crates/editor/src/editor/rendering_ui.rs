use super::{
    Editor, UiContext,
    ui::{self, SectionHeader},
};
use crate::{
    photographic::stages::{
        grain::{self, GrainPreset, GrainSettings},
        halation,
    },
    rendering::OutputTarget,
};

impl Editor {
    pub(super) fn rendering_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let show_texture = self.input().capabilities().grain;
        if show_texture {
            self.film_texture_controls(ui);
        }
        let lut_lead = if show_texture {
            ui::SectionLead::Following
        } else {
            ui::SectionLead::First
        };
        self.look_controls(ui, cx, lut_lead);
        self.preview_target_controls(ui);
    }

    fn film_texture_controls(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(!self.interaction_blocked(), |ui| {
            ui::section_with_lead(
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
                |ui| {
                    ui.indent("film-controls", |ui| {
                        self.grain_preset_controls(ui);
                        self.grain_controls(ui);
                        self.halation_controls(ui);
                    });
                },
            );
        });
    }

    fn preview_target_controls(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(!self.interaction_blocked(), |ui| {
            let target = self.document.target();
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
                                if ui.selectable_label(active, target_name(choice)).clicked()
                                    && !active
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
                        self.rendering_control(
                            ui::ControlResponse::action(ui.make_persistent_id("target"), true),
                            |output| output.display_target = selected,
                        );
                    }
                },
            );
            if action.reset {
                self.rendering_control(
                    ui::ControlResponse::action(ui.make_persistent_id("reset-target"), true),
                    |output| output.display_target = OutputTarget::DisplayP3,
                );
            }
        });
    }

    pub(super) fn rendering_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut crate::project::Rendering),
    ) {
        let Some(mut edit) = self.begin_control(response, false) else {
            return;
        };
        let result = edit.update(|project| {
            write(&mut project.rendering);
            project.rendering.grain.validate()?;
            project.rendering.halation.validate()
        });
        if let Err(error) = result {
            self.status = format!("Edit rejected: {error}");
            return;
        }
        self.commit_control(edit, response);
    }

    fn grain_preset_controls(&mut self, ui: &mut egui::Ui) {
        let grade = self.document.project_snapshot();
        let current = [GrainPreset::ThirtyFiveMm, GrainPreset::MediumFormat]
            .into_iter()
            .find(|preset| preset.matches(grade.rendering.grain, grade.rendering.halation));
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
            self.rendering_control(
                ui::ControlResponse::action(ui.make_persistent_id("grain-preset"), true),
                |output| {
                    output.grain = GrainSettings {
                        enabled: output.grain.enabled,
                        ..preset.settings()
                    };
                    output.halation = halation::HalationSettings {
                        enabled: output.halation.enabled,
                        ..preset.halation()
                    };
                },
            );
        }
    }

    fn halation_controls(&mut self, ui: &mut egui::Ui) {
        let mut settings = self.document.project_snapshot().rendering.halation;
        let changed = settings != halation::HalationSettings::default();
        let summary = if settings.active() {
            format!("{:.3}%", settings.size)
        } else {
            "Off".to_owned()
        };
        let (_, action) = ui::section(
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
            |ui| {
                let enabled = ui.checkbox(&mut settings.enabled, "Enable halation");
                self.rendering_control(ui::ControlResponse::discrete(&enabled), |output| {
                    output.halation.enabled = settings.enabled
                });
                let response = ui::ParameterRow::new(
                    "halation-strength",
                    "Strength",
                    0.0..=halation::MAX_STRENGTH,
                )
                .default_value(halation::DEFAULT_STRENGTH)
                .help("Redistribute positive light into a warm halo; 0 leaves the image unchanged.")
                .show(ui, &mut settings.strength)
                .edit;
                self.rendering_control(response, |output| {
                    output.halation.strength = settings.strength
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
                self.rendering_control(response, |output| output.halation.size = settings.size);
            },
        );
        if action.reset {
            self.rendering_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-halation"), true),
                |output| output.halation = Default::default(),
            );
        }
    }

    fn grain_controls(&mut self, ui: &mut egui::Ui) {
        let mut settings = self.document.project_snapshot().rendering.grain;
        let changed = settings != GrainSettings::default();
        let summary = if settings.enabled {
            format!("{:.3}% · a {:.3}", settings.size, settings.amount)
        } else {
            "Off".to_owned()
        };
        let (_, action) = ui::section(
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
            |ui| {
                let enabled = ui.checkbox(&mut settings.enabled, "Enable");
                self.rendering_control(ui::ControlResponse::discrete(&enabled), |output| {
                    output.grain.enabled = settings.enabled
                });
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
                self.rendering_control(response, |output| output.grain.amount = settings.amount);
                let response =
                    ui::ParameterRow::new("grain-size", "Size", grain::MIN_SIZE..=grain::MAX_SIZE)
                        .default_value(grain::DEFAULT_SIZE)
                        .step(0.001)
                        .decimals(3)
                        .unit("%")
                        .help(
                            "Scale grain and image softness together in fixed crop-relative units.",
                        )
                        .show(ui, &mut settings.size)
                        .edit;
                self.rendering_control(response, |output| {
                    output.grain = output.grain.resized(settings.size)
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
                self.rendering_control(response, |output| output.grain.colour = settings.colour);
            },
        );
        if action.reset {
            self.rendering_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-grain"), true),
                |output| output.grain = Default::default(),
            );
        }
    }
}
