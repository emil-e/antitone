use super::CONTROL_LABEL;
use crate::{
    application::UiContext,
    color::Balance,
    editor::{
        Editor,
        ui::{self, SectionHeader},
    },
    processing::{
        Characteristic, FilmInterpretation, InputSettings, MAX_GAMMA, MAX_SHOULDER, MAX_TOE,
        MIN_GAMMA, MIN_TOE, Material,
    },
};

pub(in crate::editor) mod calibration;
pub(in crate::editor) mod gamma_pivot;

impl Editor {
    pub(super) fn calibration_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let input = self.input();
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
        let (mut gamma, mut balance) = self
            .document
            .gamma_pivot
            .requested_gamma()
            .unwrap_or((characteristic.gamma, input.gamma_balance()));
        let editable = !self.interaction_blocked();
        let can_pick = self.photo_pick_available();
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
        let pivot_tool = self.gamma_pivot_tool(input.interpretation());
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
                self.film_base_controls(body, cx, dmin, can_pick);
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
                        self.response_control(gamma_row(ui), |value| value.gamma = gamma);
                        return [false; 2];
                    }
                    let control =
                        ui::BalanceControl::new("balance", ui::ColorControl::GammaBalance);
                    let (response, tools) =
                        control.leading_row(ui, [pivot_tool, pick_tool], gamma_row);
                    self.gamma_control(response, cx, |value, _| *value = gamma);
                    ui.add_enabled_ui(editable, |ui| {
                        for response in control.show(ui, &mut balance) {
                            self.gamma_control(response, cx, |_, value| *value = balance);
                        }
                    });
                    tools
                })
            },
        );
        if header.reset {
            if let Err(error) = self.reset_calibration() {
                self.status.set(format!("Reset rejected: {error}"));
            }
            return;
        }
        let [pivot, pick] = tools.unwrap_or_default();
        if pick && self.prepare_tool() {
            self.retain_photo_interaction(cx.spawn(calibration::pick_gamma));
        }
        if pivot {
            self.toggle_gamma_pivot();
        }
    }

    fn reset_calibration(&mut self) -> Result<(), crate::Error> {
        let mut edit = self.edit_project("Reset Calibration")?;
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
        self.commit_project(edit)?;
        self.document.gamma_pivot.retire_gesture();
        Ok(())
    }

    pub(super) fn negative_response_controls(&mut self, ui: &mut egui::Ui) {
        let InputSettings::Film {
            interpretation:
                FilmInterpretation::Negative {
                    characteristic: mut response,
                    material,
                    ..
                },
            ..
        } = self.input()
        else {
            return;
        };
        let editable = !self.interaction_blocked();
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
                    self.response_control(edit, |value| value.toe = response.toe);

                    let edit = ui::ParameterRow::new("shoulder", "Shoulder", 0.0..=MAX_SHOULDER)
                        .default_value(defaults.shoulder)
                        .step(0.0001)
                        .decimals(4)
                        .help("Highlight roll-off; 0 turns the shoulder off.")
                        .show(ui, &mut response.shoulder)
                        .edit;
                    self.response_control(edit, |value| value.shoulder = response.shoulder);
                });
            },
        );
        if action.reset {
            self.response_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-response"), true),
                |response| {
                    response.toe = defaults.toe;
                    response.shoulder = defaults.shoulder;
                },
            );
        }
    }

    pub(in crate::editor) fn response_control(
        &mut self,
        edit: ui::ControlResponse,
        write: impl FnOnce(&mut Characteristic),
    ) {
        let Some(mut draft) = self.begin_control(edit, CONTROL_LABEL) else {
            return;
        };
        match draft.update(|project| {
            if let Some(FilmInterpretation::Negative { characteristic, .. }) =
                project.input.film_interpretation_mut()
            {
                write(characteristic);
            }
        }) {
            Ok(()) => self.commit_control(draft, edit),
            Err(error) => self.status.set(format!("Edit rejected: {error}")),
        }
    }
}
