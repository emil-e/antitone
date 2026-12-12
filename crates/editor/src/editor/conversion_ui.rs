use super::{
    Editor, Error, UiContext,
    ui::{self, SectionHeader},
};
use crate::editor::editing::ControlScope;
use crate::processing::{FilmBaseline, FilmNoiseReduction, InputSettings};

mod geometry;
pub(super) mod negative;

const CONTROL_SCOPE: ControlScope = ControlScope::Project("Conversion settings");

impl Editor {
    pub(super) fn conversion_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        ui.push_id("conversion", |ui| {
            self.input_mode_control(ui, cx);
            if self.dialogs.is_open() {
                ui.disable();
            }
            let input = self.input();
            let InputSettings::Film {
                scan_orientation, ..
            } = input
            else {
                return;
            };

            let capabilities = input.capabilities();
            if capabilities.flat_field {
                self.flat_controls(ui, cx);
            }
            if input.is_negative() {
                self.calibration_controls(ui, cx);
            }
            self.scan_geometry_controls(ui, cx, scan_orientation, capabilities.auto_crop);
            if input.is_negative() {
                self.negative_response_controls(ui);
            }

            self.noise_reduction_controls(ui);
            self.film_white_balance_controls(ui, cx);
            self.film_exposure_controls(ui);
        });
    }

    fn film_white_balance_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let mut wb = self.document.project_snapshot().input.film_baseline().wb;
        let (responses, pick) = ui::white_balance_section(
            ui,
            "roll-white-balance",
            &mut wb,
            ui::ColorControl::FilmWb,
            !self.interaction_blocked(),
            self.photo_pick_available(),
        );
        for response in responses {
            self.film_baseline_control(response, |baseline| baseline.wb = wb);
        }
        if pick && self.prepare_tool() {
            self.retain_photo_interaction(cx.spawn(super::white_balance::pick_film_baseline));
        }
    }

    pub(super) fn film_baseline_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut FilmBaseline),
    ) {
        let Some(mut edit) = self.begin_control(response, CONTROL_SCOPE) else {
            return;
        };
        let result = edit.update(|project| {
            let baseline = project
                .input
                .film_baseline_mut()
                .ok_or(Error::InvalidParameter(
                    "a Film baseline requires Film input",
                ))?;
            write(baseline);
            Ok::<_, Error>(())
        });
        if let Err(error) = result {
            self.status = format!("Film baseline edit rejected: {error}");
            return;
        }
        self.commit_control(edit, response);
    }

    fn film_exposure_controls(&mut self, ui: &mut egui::Ui) {
        let editable = !self.interaction_blocked();
        let mut exposure = self
            .document
            .project_snapshot()
            .input
            .film_baseline()
            .exposure;
        let (_, action) = ui::section_parameters(
            ui,
            "roll-exposure",
            "Exposure",
            SectionHeader {
                summary: &format!("{:+.2} EV", exposure),
                changed: exposure != 0.,
                reset: Some(exposure != 0. && editable),
                tool: None,
                default_open: Some(false),
            },
            |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    let response = ui::ParameterRow::new(
                        "exposure",
                        "Exposure",
                        -crate::processing::MAX_EXPOSURE..=crate::processing::MAX_EXPOSURE,
                    )
                    .default_value(0.)
                    .slider_range(-3.0..=3.0)
                    .step(0.05)
                    .speed(0.01)
                    .unit("EV")
                    .slider_help(
                        "Slider: ±3 EV; type a value for up to ±16 EV. Shift-drag for finer steps.",
                    )
                    .show(ui, &mut exposure)
                    .edit;
                    self.film_baseline_control(response, |baseline| baseline.exposure = exposure);
                });
            },
        );
        if action.reset {
            self.film_baseline_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-roll-exposure"), true),
                |baseline| baseline.exposure = 0.,
            );
        }
    }

    fn noise_reduction_controls(&mut self, ui: &mut egui::Ui) {
        let Some(settings) = self.input().noise_reduction() else {
            return;
        };
        let editable = !self.interaction_blocked();
        let defaults = FilmNoiseReduction::default();
        let changed = !settings.is_default();

        ui.add_enabled_ui(editable, |ui| {
            let (_, action) = ui::section_parameters(
                ui,
                "roll-noise-reduction",
                "Noise Reduction",
                ui::SectionHeader {
                    summary: if settings.enabled() { "On" } else { "Off" },
                    changed,
                    reset: Some(changed && editable),
                    tool: None,
                    default_open: Some(false),
                },
                |ui| {
                    let mut grain_size = settings.grain_size;
                    let response = ui::ParameterRow::new(
                        "denoise-grain-size",
                        "Grain Size",
                        FilmNoiseReduction::MIN_GRAIN_SIZE..=FilmNoiseReduction::MAX_GRAIN_SIZE,
                    )
                    .default_value(defaults.grain_size)
                    .logarithmic(true)
                    .step(0.05)
                    .unit("px")
                    .help("Raise to target broader film noise. Measured in original-image pixels.")
                    .show(ui, &mut grain_size)
                    .edit;
                    edit_noise_reduction(self, response, |settings| {
                        settings.grain_size = grain_size
                    });

                    let (response, luminance) = noise_reduction_amount(
                        ui,
                        "denoise-luminance",
                        "Luminance",
                        "Set how much brightness noise to remove without smoothing colour.",
                        settings.luminance,
                    );
                    edit_noise_reduction(self, response, |settings| settings.luminance = luminance);

                    let (response, chroma) = noise_reduction_amount(
                        ui,
                        "denoise-chroma",
                        "Chroma",
                        "Reduce colour variations without smoothing luminance grain.",
                        settings.chroma,
                    );
                    edit_noise_reduction(self, response, |settings| settings.chroma = chroma);
                },
            );
            if action.reset {
                edit_noise_reduction(
                    self,
                    ui::ControlResponse::action(
                        ui.make_persistent_id("reset-noise-reduction"),
                        true,
                    ),
                    |settings| *settings = defaults,
                );
            }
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

fn edit_noise_reduction(
    editor: &mut Editor,
    response: ui::ControlResponse,
    write: impl FnOnce(&mut FilmNoiseReduction),
) {
    let Some(mut edit) = editor.begin_control(response, CONTROL_SCOPE) else {
        return;
    };
    let result = edit.update(|project| {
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
    if let Err(error) = result {
        editor.status = format!("Noise reduction edit rejected: {error}");
        return;
    }
    editor.commit_control(edit, response);
}
