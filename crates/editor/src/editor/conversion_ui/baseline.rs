use super::{CONTROL_LABEL, Negative};
use crate::{
    Error,
    editor::ui::{self, SectionHeader},
    processing::{FilmBaseline, FilmNoiseReduction, InputSettings},
};

impl Negative {
    pub(super) fn film_white_balance_controls(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        picks: &mut super::picks::Picks,
    ) {
        let Some(input) = self.input() else {
            return;
        };
        let mut wb = input.film_baseline().wb;
        let (responses, pick) = ui::white_balance_section(
            ui,
            "roll-white-balance",
            &mut wb,
            ui::ColorControl::FilmWb,
            !pass.cx.has_modal(),
            Some(ui::white_balance_picker(self.photo_pick_available(pass))),
        );
        for response in responses {
            self.film_baseline_control(pass, response, |baseline| baseline.wb = wb);
        }
        if pick {
            picks.start_film(&pass.cx);
        }
    }

    pub(in crate::editor) fn film_baseline_control(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut FilmBaseline),
    ) {
        pass.project_control(&self.writer, response, CONTROL_LABEL, None, |project| {
            let baseline = project
                .input
                .film_baseline_mut()
                .ok_or(Error::InvalidParameter(
                    "a Film baseline requires Film input",
                ))?;
            write(baseline);
            Ok(())
        });
    }

    pub(super) fn film_exposure_controls(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        let Some(input) = self.input() else {
            return;
        };
        let editable = !pass.cx.has_modal();
        let mut exposure = input.film_baseline().exposure;
        let (_, action) = ui::section_parameters(
            ui,
            "roll-exposure",
            "Exposure",
            SectionHeader {
                summary: &format!("{:+.2} EV", exposure),
                changed: exposure != ui::DEFAULT_EXPOSURE,
                reset: Some(exposure != ui::DEFAULT_EXPOSURE && editable),
                tool: None,
                default_open: Some(false),
            },
            |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    let response = ui::ParameterRow::exposure().show(ui, &mut exposure).edit;
                    self.film_baseline_control(pass, response, |baseline| {
                        baseline.exposure = exposure
                    });
                });
            },
        );
        if action.reset {
            self.film_baseline_control(
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("reset-roll-exposure"), true),
                |baseline| baseline.exposure = ui::DEFAULT_EXPOSURE,
            );
        }
    }

    pub(super) fn noise_reduction_controls(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        colour: bool,
    ) {
        let Some(settings) = self.input().and_then(|input| input.noise_reduction()) else {
            return;
        };
        let editable = !pass.cx.has_modal();
        let defaults = FilmNoiseReduction::default();
        let changed = !settings.is_default();

        ui.add_enabled_ui(editable, |ui| {
            let (_, action) = ui::section_parameters(
                ui,
                "roll-noise-reduction",
                "Noise Reduction",
                SectionHeader {
                    summary: if settings.enabled() { "On" } else { "Off" },
                    changed,
                    reset: Some(changed && editable),
                    tool: None,
                    default_open: Some(false),
                },
                |ui| {
                    let mut scale = settings.scale;
                    let response = ui::ParameterRow::new(
                        "denoise-scale",
                        "Scale",
                        FilmNoiseReduction::MIN_SCALE..=FilmNoiseReduction::MAX_SCALE,
                    )
                    .default_value(defaults.scale)
                    .logarithmic(true)
                    .step(0.01)
                    .unit("×")
                    .help("Judge at 1:1. Raise for coarser grain, lower to retain finer detail.")
                    .show(ui, &mut scale)
                    .edit;
                    self.edit_noise_reduction(pass, response, |settings| settings.scale = scale);

                    let (response, luminance) = noise_reduction_amount(
                        ui,
                        "denoise-luminance",
                        "Luminance",
                        "Set how much brightness noise to remove without smoothing colour.",
                        settings.luminance,
                    );
                    self.edit_noise_reduction(pass, response, |settings| {
                        settings.luminance = luminance
                    });

                    if !colour {
                        return;
                    }
                    let (response, chroma) = noise_reduction_amount(
                        ui,
                        "denoise-chroma",
                        "Chroma",
                        "Reduce colour variations without smoothing luminance grain.",
                        settings.chroma,
                    );
                    self.edit_noise_reduction(pass, response, |settings| settings.chroma = chroma);
                },
            );
            if action.reset {
                self.edit_noise_reduction(
                    pass,
                    ui::ControlResponse::action(
                        ui.make_persistent_id("reset-noise-reduction"),
                        true,
                    ),
                    |settings| {
                        settings.scale = defaults.scale;
                        settings.luminance = defaults.luminance;
                        if colour {
                            settings.chroma = defaults.chroma;
                        }
                    },
                );
            }
        });
    }

    fn edit_noise_reduction(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut FilmNoiseReduction),
    ) {
        pass.project_control(&self.writer, response, CONTROL_LABEL, None, |project| {
            let InputSettings::Film {
                noise_reduction, ..
            } = &mut project.input
            else {
                return Err(Error::InvalidParameter(
                    "noise reduction requires Film negative",
                ));
            };
            write(noise_reduction);
            noise_reduction.validate()
        });
    }
}

fn noise_reduction_amount(
    ui: &mut egui::Ui,
    key: &str,
    label: &str,
    help: &str,
    value: f64,
) -> (ui::ControlResponse, f64) {
    let mut percent = value * 100.;
    let response = ui::ParameterRow::new(key, label, 0. ..=100.)
        .default_value(0.)
        .step(1.)
        .decimals(0)
        .unit("%")
        .help(help)
        .show(ui, &mut percent)
        .edit;
    (response, percent / 100.)
}
