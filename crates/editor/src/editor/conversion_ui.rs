use super::{
    Editor, Error, UiContext,
    ui::{self, SectionHeader},
};

use crate::{
    application::Task,
    processing::{FilmBaseline, FilmNoiseReduction, InputSettings},
};

mod film;
mod geometry;
pub(super) mod negative;

const CONTROL_LABEL: &str = "Conversion settings";

/// These measurements belong to the visit whose pixels were picked.
#[derive(Default)]
pub(super) struct Picks {
    pub dmin: Option<Task<()>>,
    pub gamma: Option<Task<()>>,
    pub white_balance: Option<Task<()>>,
}

impl Editor {
    pub(super) fn conversion_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        ui.push_id("conversion", |ui| {
            self.input_mode_control(ui, cx);
            if self.dialogs.is_open() {
                ui.disable();
            }
            let input = self.input();
            let Some(scan) = input.scan() else {
                return;
            };
            self.material_control(ui, input.is_colour_negative());
            let colour = self.document.project_snapshot().input.is_colour_negative();
            if colour {
                self.scan_light_controls(ui, scan.illumination);
            }
            let capabilities = input.capabilities();
            if capabilities.flat_field {
                self.flat_controls(ui, cx);
            }
            self.calibration_controls(ui, cx);
            self.scan_geometry_controls(ui, cx, scan.orientation, capabilities.auto_crop);
            self.negative_response_controls(ui);
            self.noise_reduction_controls(ui, colour);
            if colour {
                self.film_white_balance_controls(ui, cx);
            }
            self.film_exposure_controls(ui);
        });
    }

    fn flat_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let correction = self.display_correction(&cx.executor());
        let context = self.context(cx);
        if let Some(choice) =
            self.document
                .flat
                .show(ui, &correction, &mut self.file_picker, &context)
        {
            self.document.flat.reference_picker = cx.spawn(move |cx| async move {
                if let Some(path) = choice.await {
                    cx.update(|editor| editor.begin_flat_edit(path, None, &cx));
                }
            });
        }
    }

    pub(super) fn begin_flat_edit(
        &mut self,
        path: std::path::PathBuf,
        region: Option<crate::raw::Rect>,
        cx: &UiContext<'_, Self>,
    ) {
        let context = self.context(cx);
        let sources = self.document.acquisition.clone();
        if self
            .document
            .flat
            .open(
                path,
                region,
                sources,
                super::canvas::SourceView::new(&self.display),
                &context,
            )
            .is_some()
        {
            self.enter_tool_view();
        }
    }

    fn film_white_balance_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let mut wb = self.document.project_snapshot().input.film_baseline().wb;
        let (responses, pick) = ui::white_balance_section(
            ui,
            "roll-white-balance",
            &mut wb,
            ui::ColorControl::FilmWb,
            !self.interaction_blocked(),
            Some(ui::white_balance_picker(self.photo_pick_available())),
        );
        for response in responses {
            self.film_baseline_control(response, |baseline| baseline.wb = wb);
        }
        if pick {
            self.start_film_balance(cx);
        }
    }

    pub(super) fn start_film_balance(&mut self, cx: &UiContext<'_, Self>) {
        self.document.visit.conversion.white_balance = self
            .document
            .visit
            .balance
            .clone()
            .start_film(&self.context(cx));
        if self.document.visit.conversion.white_balance.is_none() {
            self.status.set("Application stopped");
        }
    }

    pub(super) fn film_baseline_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut FilmBaseline),
    ) {
        let Some(mut edit) = self.begin_control(response, CONTROL_LABEL) else {
            return;
        };
        let result = edit.try_update(|project| {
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
            self.status
                .set(format!("Film baseline edit rejected: {error}"));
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
                changed: exposure != ui::DEFAULT_EXPOSURE,
                reset: Some(exposure != ui::DEFAULT_EXPOSURE && editable),
                tool: None,
                default_open: Some(false),
            },
            |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    let response = ui::ParameterRow::exposure().show(ui, &mut exposure).edit;
                    self.film_baseline_control(response, |baseline| baseline.exposure = exposure);
                });
            },
        );
        if action.reset {
            self.film_baseline_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-roll-exposure"), true),
                |baseline| baseline.exposure = ui::DEFAULT_EXPOSURE,
            );
        }
    }

    fn noise_reduction_controls(&mut self, ui: &mut egui::Ui, colour: bool) {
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
                    edit_noise_reduction(self, response, |settings| settings.scale = scale);

                    let (response, luminance) = noise_reduction_amount(
                        ui,
                        "denoise-luminance",
                        "Luminance",
                        "Set how much brightness noise to remove without smoothing colour.",
                        settings.luminance,
                    );
                    edit_noise_reduction(self, response, |settings| settings.luminance = luminance);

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
    let Some(mut edit) = editor.begin_control(response, CONTROL_LABEL) else {
        return;
    };
    let result = edit.try_update(|project| {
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
        editor
            .status
            .set(format!("Noise reduction edit rejected: {error}"));
        return;
    }
    editor.commit_control(edit, response);
}
