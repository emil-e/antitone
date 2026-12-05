use crate::{
    application::UiContext,
    color::Balance,
    editor::{
        Editor,
        ui::{self, ControlResponse, SectionHeader},
    },
    processing::{
        DEFAULT_GAMMA, DEFAULT_TOE, FilmInterpretation, InputInterpretation, MAX_GAMMA,
        MAX_SHOULDER, MAX_TOE, MIN_GAMMA, MIN_TOE, Response,
    },
};

pub(in crate::editor) mod calibration;
pub(in crate::editor) mod gamma_pivot;

impl Editor {
    pub(super) fn negative_interpretation_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) {
        self.calibration_controls(ui, cx);
        self.gamma_balance_controls(ui, cx);
        self.negative_response_controls(ui);
    }

    fn gamma_balance_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let input = self.input().interpretation();
        let InputInterpretation::Film(FilmInterpretation::Negative {
            gamma,
            gamma_balance: balance,
            dmin,
            dmax,
            ..
        }) = input
        else {
            return;
        };
        let (mut gamma, mut balance) = self
            .document
            .gamma_pivot
            .requested_gamma()
            .unwrap_or((gamma, balance));
        let editable = !self.interaction_blocked();
        let can_pick = self.photo_pick_available();
        let calibrated = dmin.is_some() && dmax.is_some();
        let inversion_changed = gamma != DEFAULT_GAMMA || balance != Balance::default();
        let (_, reset) = ui::section_with_secondary_tool(
            ui,
            "roll-gamma-balance",
            "Gamma & balance",
            ui::SectionHeader {
                summary: &format!(
                    "Gamma {gamma:.2} · Balance {}",
                    if balance == Balance::default() {
                        "neutral"
                    } else {
                        "adjusted"
                    }
                ),
                changed: inversion_changed,
                reset: Some(inversion_changed && editable),
                tool: Some(ui::SectionTool {
                    help: if calibrated {
                        "Set gamma balance and Roll WB from one neutral patch."
                    } else {
                        "Measure Dmin and Dmax first."
                    },
                    ..ui::balance_pick_tool(can_pick && calibrated, calibration::GAMMA_PICK_LABEL)
                }),
                default_open: Some(true),
            },
            self.gamma_pivot_tool(input),
            |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    let response = ui::ParameterRow::new("gamma", "Gamma", MIN_GAMMA..=MAX_GAMMA)
                        .default_value(DEFAULT_GAMMA)
                        .show(ui, &mut gamma)
                        .edit;
                    self.gamma_control(response, cx, |value, _| *value = gamma);
                });
                ui.add_enabled_ui(editable, |ui| {
                    for response in
                        ui::BalanceControl::new("balance", ui::ColorControl::GammaBalance)
                            .show(ui, &mut balance)
                    {
                        self.gamma_control(response, cx, |_, value| *value = balance);
                    }
                });
            },
        );
        if reset.tool && self.prepare_tool() {
            self.retain_photo_interaction(cx.spawn(calibration::pick_gamma));
        }
        if reset.reset {
            self.gamma_control(
                ControlResponse::action(ui.make_persistent_id("reset-gamma-balance"), true),
                cx,
                |gamma, balance| {
                    *gamma = DEFAULT_GAMMA;
                    *balance = Balance::default();
                },
            );
        }
        if reset.secondary_tool {
            self.toggle_gamma_pivot();
        }
    }

    pub(in crate::editor) fn gamma_control(
        &mut self,
        response: ControlResponse,
        cx: &UiContext<'_, Self>,
        write: impl FnOnce(&mut f64, &mut Balance),
    ) {
        let Some((starting_input, starting_wb)) = self.prepare_gamma_control(response) else {
            return;
        };
        let Some(mut edit) = self.begin_control(response, false) else {
            return;
        };
        let accepted = self.document.project.input.interpretation();
        let updated = edit.update(|project| {
            if let Some(FilmInterpretation::Negative {
                gamma,
                gamma_balance: balance,
                ..
            }) = project.input.film_interpretation_mut()
            {
                write(gamma, balance);
                true
            } else {
                false
            }
        });
        if !updated {
            return;
        }
        let proposed = edit.preview().snapshot().unwrap().input.interpretation();
        let gamma_changed = !gamma_pivot::same_gamma(accepted, proposed);
        if gamma_changed && self.gamma_compensation_required(starting_input, proposed) {
            drop(edit);
            self.compensate_gamma((starting_input, starting_wb), proposed, response, cx);
            return;
        }
        if self.finish_direct_gamma_control(response, gamma_changed)
            && self.document.gamma_pivot.enabled()
            && proposed == starting_input
        {
            edit.update(|project| project.roll.wb = starting_wb);
        }
        self.commit_control(edit, response);
    }

    fn negative_response_controls(&mut self, ui: &mut egui::Ui) {
        let InputInterpretation::Film(FilmInterpretation::Negative { mut response, .. }) =
            self.input().interpretation()
        else {
            return;
        };
        let editable = !self.interaction_blocked();
        let defaults = Response::film();
        let changed = response != defaults;
        let summary = format!(
            "Toe {:.2} · Shoulder {:.4}",
            response.toe, response.shoulder
        );
        let (_, action) = ui::section(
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
                        .default_value(DEFAULT_TOE)
                        .show(ui, &mut response.toe)
                        .edit;
                    self.response_control(edit, |value| value.toe = response.toe);

                    let edit = ui::ParameterRow::new("shoulder", "Shoulder", 0.0..=MAX_SHOULDER)
                        .default_value(0.)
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
                |response| *response = defaults,
            );
        }
    }

    pub(in crate::editor) fn response_control(
        &mut self,
        edit: ui::ControlResponse,
        write: impl FnOnce(&mut Response),
    ) {
        let Some(mut draft) = self.begin_control(edit, false) else {
            return;
        };
        draft.update(|project| {
            if let Some(FilmInterpretation::Negative { response, .. }) =
                project.input.film_interpretation_mut()
            {
                write(response);
            }
        });
        self.commit_control(draft, edit);
    }
}
