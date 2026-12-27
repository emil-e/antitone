use super::{CONTROL_LABEL, Negative};
use crate::{
    color::Balance,
    editor::ui::{self, SectionHeader},
    processing::{
        Characteristic, FilmInterpretation, InputSettings, MAX_GAMMA, MAX_SHOULDER, MAX_TOE,
        MIN_GAMMA, MIN_TOE, Material,
    },
};

pub(in crate::editor) mod calibration;
mod gamma_pivot;

impl Negative {
    pub(super) fn calibration_controls(
        &mut self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        picks: &mut super::picks::Picks,
    ) {
        let Some(input) = self.input() else {
            return;
        };
        let InputSettings::Film {
            interpretation:
                FilmInterpretation::Negative {
                    material,
                    characteristic,
                    dmin,
                },
            ..
        } = input
        else {
            return;
        };
        let default_gamma = material.default_characteristic().gamma;
        let mut gamma = characteristic.gamma;
        let mut balance = input.gamma_balance();
        let editable = !pass.cx.has_modal();
        let can_pick = self.photo_pick_available(pass);
        let calibrated = dmin.is_some();
        let changed = calibrated || gamma != default_gamma || balance != Balance::default();
        let pick_tool = ui::SectionTool {
            help: if calibrated {
                "Set gamma balance from a neutral patch denser than film base."
            } else {
                "Measure Dmin first."
            },
            ..ui::balance_pick_tool(can_pick && calibrated, calibration::GAMMA_PICK_LABEL)
        };
        let pivot_tool = self.gamma_pivot_tool(pass);
        let base_summary = if calibrated {
            "Dmin set"
        } else {
            "Dmin not set"
        };
        let (tools, header) = ui::section_mixed(
            ui,
            "roll-calibration",
            "Calibration",
            SectionHeader {
                summary: &format!("{base_summary} · Gamma {gamma:.2}"),
                changed,
                reset: Some(changed && editable),
                tool: None,
                default_open: Some(true),
            },
            ui::SectionLead::Following,
            |body| {
                self.film_base_controls(body, pass, dmin, can_pick, picks);
                body.parameters(|ui| {
                    let mut gamma_row = |ui: &mut egui::Ui| {
                        ui.add_enabled_ui(editable, |ui| {
                            ui::ParameterRow::new("gamma", "Gamma", MIN_GAMMA..=MAX_GAMMA)
                                .default_value(default_gamma)
                                .show(ui, &mut gamma)
                                .edit
                        })
                        .inner
                    };
                    if !material.is_colour() {
                        self.response_control(pass, gamma_row(ui), |value| value.gamma = gamma);
                        return [false; 2];
                    }
                    let control =
                        ui::BalanceControl::new("balance", ui::ColorControl::GammaBalance);
                    let (response, tools) =
                        control.leading_row(ui, [pivot_tool, pick_tool], gamma_row);
                    self.gamma_control(pass, response, |value, _| *value = gamma);
                    ui.add_enabled_ui(editable, |ui| {
                        for response in control.show(ui, &mut balance) {
                            self.gamma_control(pass, response, |_, value| *value = balance);
                        }
                    });
                    tools
                })
            },
        );
        if header.reset {
            if let Err(error) = self.reset_calibration() {
                pass.cx.status(format!("Reset rejected: {error}"));
            }
            return;
        }
        let [pivot, pick] = tools.unwrap_or_default();
        if pick {
            picks.start_gamma(&pass.cx);
        }
        if pivot {
            self.toggle_gamma_pivot(pass);
        }
    }

    fn reset_calibration(&self) -> Result<(), crate::Error> {
        let mut edit = self.writer.edit("Reset Calibration")?;
        edit.try_update(|project| {
            let Some(FilmInterpretation::Negative {
                dmin,
                characteristic,
                material,
            }) = project.input.film_interpretation_mut()
            else {
                return Err(crate::Error::InvalidParameter(
                    "calibration requires a negative input",
                ));
            };
            *dmin = None;
            characteristic.gamma = material.default_characteristic().gamma;
            if let Material::Colour { gamma_balance } = material {
                *gamma_balance = Balance::default();
            }
            Ok(())
        })?;
        self.writer.commit(edit)
    }

    pub(super) fn negative_response_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        let Some(InputSettings::Film {
            interpretation:
                FilmInterpretation::Negative {
                    characteristic: mut response,
                    material,
                    ..
                },
            ..
        }) = self.input()
        else {
            return;
        };
        let editable = !pass.cx.has_modal();
        let defaults = material.default_characteristic();
        let changed = response.toe != defaults.toe || response.shoulder != defaults.shoulder;
        let summary = format!(
            "Toe {:.2} · Shoulder {:.4}",
            response.toe, response.shoulder
        );
        let (_, action) = ui::section_parameters(
            ui,
            "roll-response",
            "Toe & shoulder",
            SectionHeader {
                summary: &summary,
                changed,
                reset: Some(changed && editable),
                tool: None,
                default_open: Some(false),
            },
            |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    let edit = ui::ParameterRow::new("toe", "Toe", MIN_TOE..=MAX_TOE)
                        .default_value(defaults.toe)
                        .show(ui, &mut response.toe)
                        .edit;
                    self.response_control(pass, edit, |value| value.toe = response.toe);

                    let edit = ui::ParameterRow::new("shoulder", "Shoulder", 0.0..=MAX_SHOULDER)
                        .default_value(defaults.shoulder)
                        .step(0.0001)
                        .decimals(4)
                        .help("Highlight roll-off; 0 turns the shoulder off.")
                        .show(ui, &mut response.shoulder)
                        .edit;
                    self.response_control(pass, edit, |value| value.shoulder = response.shoulder);
                });
            },
        );
        if action.reset {
            self.response_control(
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("reset-response"), true),
                |response| {
                    response.toe = defaults.toe;
                    response.shoulder = defaults.shoulder;
                },
            );
        }
    }

    pub(in crate::editor) fn response_control(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut Characteristic),
    ) {
        pass.project_control(&self.writer, response, CONTROL_LABEL, None, |project| {
            if let Some(FilmInterpretation::Negative { characteristic, .. }) =
                project.input.film_interpretation_mut()
            {
                write(characteristic);
            }
            Ok(())
        });
    }
}
