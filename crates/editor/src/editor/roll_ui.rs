use super::{
    Editor, Error, Orientation, UiContext, auto_crop,
    ui::{self, SectionHeader},
};
use crate::processing::{FilmNoiseReduction, InputSettings, RollSettings};

pub(super) mod negative;

impl Editor {
    pub(super) fn roll_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        ui.push_id("roll", |ui| {
            self.input_mode_control(ui, cx);
            if self.dialogs.is_open() {
                ui.disable();
            }

            let input = self.input();
            if input.capabilities().flat_field {
                self.flat_controls(ui, cx);
            }
            if input.is_negative() {
                self.negative_interpretation_controls(ui, cx);
            }
            self.noise_reduction_controls(ui);
            ui.scope(|ui| {
                self.roll_white_balance_controls(ui, cx);
                self.roll_exposure_controls(ui);
            });
        });
    }

    fn roll_white_balance_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let mut wb = self.document.project_snapshot().roll.wb;
        let (responses, pick) = ui::white_balance_section(
            ui,
            "roll-white-balance",
            &mut wb,
            ui::ColorControl::RollWb,
            !self.interaction_blocked(),
            self.photo_pick_available(),
        );
        for response in responses {
            self.roll_grade_control(response, |roll| roll.wb = wb);
        }
        if pick && self.prepare_tool() {
            self.retain_photo_interaction(cx.spawn(super::white_balance::pick_roll));
        }
    }

    pub(super) fn roll_grade_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut RollSettings),
    ) {
        let Some(mut edit) = self.begin_control(response, false) else {
            return;
        };
        edit.update(|project| write(&mut project.roll));
        self.commit_control(edit, response);
    }

    fn roll_exposure_controls(&mut self, ui: &mut egui::Ui) {
        let editable = !self.interaction_blocked();
        let mut exposure = self.document.project_snapshot().roll.exposure;
        let (_, action) = ui::section(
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
                    self.roll_grade_control(response, |roll| roll.exposure = exposure);
                });
            },
        );
        if action.reset {
            self.roll_grade_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-roll-exposure"), true),
                |roll| roll.exposure = 0.,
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
            let (_, action) = ui::section(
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
    let Some(mut edit) = editor.begin_control(response, false) else {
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

pub(super) fn tool_shelf(editor: &mut Editor, ui: &mut egui::Ui, cx: &UiContext<'_, Editor>) {
    use ui::icons::Icon;
    use ui::{ToolButton, ToolShelf};
    let reviewing = editor.document.analysis_review().is_some();
    let analyzing = editor.document.analysis_operation().is_some();
    let capabilities = editor.document.project.input.capabilities();
    let commands = !editor.interaction_blocked()
        && editor.selected_area().is_some()
        && !editor.tool_interacting()
        && !editor.dialogs.is_open();

    ToolShelf::show(ui, |ui| {
        for (icon, name, help, action) in [
            (
                Icon::TurnLeft,
                "Turn left",
                "Turn the shared scan baseline 90° left.",
                OrientationAction::Left,
            ),
            (
                Icon::TurnRight,
                "Turn right",
                "Turn the shared scan baseline 90° right.",
                OrientationAction::Right,
            ),
            (
                Icon::FlipHorizontal,
                "Flip horizontal",
                "Flip all scans left/right.",
                OrientationAction::Horizontal,
            ),
            (
                Icon::FlipVertical,
                "Flip vertical",
                "Flip all scans top/bottom.",
                OrientationAction::Vertical,
            ),
            (
                Icon::Reset,
                "Reset scan orientation",
                "Reset the shared scan orientation.",
                OrientationAction::Reset,
            ),
        ] {
            if ToolButton::command(icon, name, help)
                .enabled(
                    commands
                        && (!matches!(action, OrientationAction::Reset)
                            || !editor.document.project.orientation.is_identity()),
                )
                .show(ui)
                .clicked()
            {
                apply_orientation(editor, action);
            }
        }
        if capabilities.auto_crop || capabilities.roll_analysis || reviewing {
            ui.separator();
        }
        if capabilities.auto_crop {
            let cropping = editor
                .current_tool()
                .is_some_and(|tool| tool.is::<auto_crop::AutoCropTool>());
            if ToolButton::tool(
                Icon::BatchCrop,
                "Auto-crop roll",
                "Propose crop and straightening for the whole roll.",
                cropping,
            )
            .enabled(cropping || auto_crop::review_available(editor))
            .show(ui)
            .clicked()
            {
                if cropping {
                    editor.cancel_active_tool();
                } else {
                    auto_crop::start_review(
                        editor,
                        editor.document.project.source_ids().collect::<Vec<_>>(),
                        "Whole roll",
                        cx,
                    );
                }
            }
        }
        if capabilities.roll_analysis || reviewing {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let help = if analyzing {
                    "Exit analysis without applying the proposal."
                } else {
                    "Analyze the roll to estimate a starting grade from reviewed sampling areas."
                };
                if ToolButton::tool(Icon::Analyze, "Analyze", help, analyzing)
                    .enabled(
                        editor.tool_start_available()
                            && editor.document.visit.current_source.is_some(),
                    )
                    .emphasized()
                    .show(ui)
                    .clicked()
                {
                    if analyzing {
                        editor.cancel_active_tool();
                    } else {
                        editor.request_analysis(cx);
                    }
                }
            });
        }
    });
}

enum OrientationAction {
    Left,
    Right,
    Horizontal,
    Vertical,
    Reset,
}

fn apply_orientation(editor: &mut Editor, action: OrientationAction) {
    let result = (|| -> Result<(), Error> {
        let mut draft = editor.edit_project("Roll orientation")?;
        draft.update(|project| match action {
            OrientationAction::Left => project.orientation.turn_counterclockwise(),
            OrientationAction::Right => project.orientation.turn_clockwise(),
            OrientationAction::Horizontal => project.orientation.flip_horizontal ^= true,
            OrientationAction::Vertical => project.orientation.flip_vertical ^= true,
            OrientationAction::Reset => project.orientation = Orientation::default(),
        });
        editor.commit_project(draft)
    })();
    if let Err(error) = result {
        editor.status = format!("Orientation rejected: {error}");
        return;
    }
    editor.fit_photo_view();
}
