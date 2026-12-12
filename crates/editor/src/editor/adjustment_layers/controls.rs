use super::{Editor, Target, UiContext, ui};
use crate::adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage, AdjustmentLayerSettings};

pub(super) struct LayerControls {
    target: Target,
    adjustment: Option<AdjustmentLayer>,
}

impl LayerControls {
    pub(super) fn selected(editor: &Editor) -> Self {
        let target = editor.adjustment_layer_target();
        let adjustment = match (editor.document.visit.current_source, target) {
            (Some(source), Target::Layer(id)) => editor
                .document
                .project_snapshot()
                .source(source)
                .ok()
                .and_then(|source| source.adjustment_layers.as_ref())
                .and_then(|layers| layers.get(id))
                .map(|record| record.adjustment),
            _ => None,
        };
        Self { target, adjustment }
    }

    pub(super) fn mask(
        &self,
        editor: &mut Editor,
        body: &mut ui::SectionBody<'_>,
        available: bool,
    ) {
        let (Target::Layer(id), Some(adjustment)) = (self.target, self.adjustment) else {
            return;
        };
        let control_id = (
            "mask-input",
            editor.document.visit.current_source,
            self.target,
        );
        body.parameters(|ui| {
            ui.push_id(control_id, |ui| {
                let mut strength = adjustment.strength;
                let editable = available && adjustment.enabled;
                let response = ui
                    .add_enabled_ui(editable, |ui| {
                        ui::ParameterRow::new("strength", "Strength", 0.0..=1.0)
                            .default_value(1.)
                            .help("Scale the adjustment from no effect to full strength.")
                            .show(ui, &mut strength)
                            .edit
                    })
                    .inner;
                editor.photo_control(response, |adjustment| adjustment.strength = strength);

                if let AdjustmentLayerCoverage::Radial { mut feather, .. } = adjustment.mask {
                    let response = ui
                        .add_enabled_ui(editable && adjustment.strength > 0., |ui| {
                            ui::ParameterRow::new("feather", "Feather", 0.0..=1.0)
                                .default_value(crate::editor::mask_editor::DEFAULT_RADIAL_FEATHER)
                                .help("Soften the oval's edge; 0 is hard, 1 fades across the full radius.")
                                .show(ui, &mut feather)
                                .edit
                        })
                        .inner;
                    editor.photo_control(response, |adjustment| {
                        if let AdjustmentLayerCoverage::Radial { feather: value, .. } = &mut adjustment.mask {
                            *value = feather;
                        }
                    });
                }
            });
        });

        if adjustment.mask != (AdjustmentLayerCoverage::Global {}) {
            let mut invert = adjustment.invert;
            let mut show = editor.document.visit.adjustment_layers.show_coverage;
            body.controls(|ui| {
                ui.add_enabled_ui(available, |ui| {
                    ui::icons::row_at(ui, ui::INSPECTOR_ROW_HEIGHT, |ui| {
                        let response = ui.add_enabled(
                            adjustment.enabled && adjustment.strength > 0.,
                            egui::Checkbox::new(&mut invert, "Invert mask"),
                        );
                        if response.changed()
                            && let Err(error) = editor.edit_adjustment_layers(|layers| {
                                layers.edit(id, |layer| layer.invert = invert)
                            })
                        {
                            editor.status = format!("Adjustment edit rejected: {error}");
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let overlay = ui::icons::toggle_at(
                                ui,
                                ui::Icon::Eye,
                                &mut show,
                                "Mask overlay",
                                "Show mask coverage",
                                ui::INSPECTOR_ROW_HEIGHT,
                            );
                            if overlay.clicked() {
                                editor.focus_layer_list(ui);
                                editor.document.visit.adjustment_layers.show_coverage = show;
                            }
                        });
                    });
                });
            });
        }
    }

    pub(super) fn grading(
        &self,
        editor: &mut Editor,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Editor>,
    ) {
        let effective = self
            .adjustment
            .is_some_and(|layer| layer.enabled && layer.strength > 0.);
        let editable = effective && editor.adjustment_layer_actions_available();
        let can_pick = effective && editor.photo_pick_available();
        let mut photo = self.adjustment.map(|layer| layer.photo).unwrap_or_default();

        ui.push_id(
            (
                "photo-input",
                editor.document.visit.current_source,
                self.target,
            ),
            |ui| {
                ui.add_enabled_ui(editable, |ui| self.exposure(editor, ui, photo.exposure));
                self.white_balance(editor, ui, cx, photo.wb, editable, can_pick);
                ui.add_enabled_ui(editable, |ui| {
                    self.tone(editor, ui, &mut photo);
                    self.saturation(editor, ui, &mut photo);
                });
            },
        );
    }

    fn exposure(&self, editor: &mut Editor, ui: &mut egui::Ui, mut exposure: f64) {
        let (_, action) = ui::section_parameters(
            ui,
            "photo-exposure",
            "Exposure",
            ui::SectionHeader {
                summary: &format!("{exposure:+.2} EV"),
                changed: exposure != 0.,
                reset: Some(exposure != 0.),
                tool: None,
                default_open: Some(true),
            },
            |ui| {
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
                editor.photo_control(response, |adjustment| adjustment.photo.exposure = exposure);
            },
        );
        if action.reset {
            editor.photo_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-photo-exposure"), true),
                |adjustment| adjustment.photo.exposure = 0.,
            );
        }
    }

    fn white_balance(
        &self,
        editor: &mut Editor,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Editor>,
        mut wb: crate::color::Balance,
        editable: bool,
        can_pick: bool,
    ) {
        let (responses, pick) = ui::white_balance_section(
            ui,
            "photo-white-balance",
            &mut wb,
            ui::ColorControl::WhiteBalance,
            editable,
            can_pick,
        );
        for response in responses {
            editor.photo_control(response, |adjustment| adjustment.photo.wb = wb);
        }
        if pick && editor.prepare_tool() {
            editor.retain_photo_interaction(cx.spawn(crate::editor::white_balance::pick_layer));
        }
    }

    fn tone(&self, editor: &mut Editor, ui: &mut egui::Ui, photo: &mut AdjustmentLayerSettings) {
        let defaults = AdjustmentLayerSettings::default();
        let ranges_changed =
            photo.shadows != defaults.shadows || photo.highlights != defaults.highlights;
        let changed = ranges_changed
            || photo.contrast != defaults.contrast
            || photo.pivot != defaults.pivot
            || photo.tone_colour_preservation != defaults.tone_colour_preservation;
        let summary = if ranges_changed {
            format!(
                "{:.2} · S {:+.2} · H {:+.2}",
                photo.contrast, photo.shadows, photo.highlights
            )
        } else {
            format!(
                "{:.2} · Pivot {:.3} · Preserve {:.2}",
                photo.contrast, photo.pivot, photo.tone_colour_preservation
            )
        };
        let (_, action) = ui::section_parameters(
            ui,
            "photo-contrast",
            "Tone",
            ui::SectionHeader {
                summary: &summary,
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            |ui| {
                let response = ui::ParameterRow::new(
                    "contrast",
                    "Contrast",
                    crate::photographic::stages::grading::CONTRAST_RANGE,
                )
                .default_value(defaults.contrast)
                .help("Adjust contrast around Pivot; 1 leaves contrast unchanged.")
                .show(ui, &mut photo.contrast)
                .edit;
                editor.photo_control(response, |adjustment| {
                    adjustment.photo.contrast = photo.contrast
                });
                let response = ui::ParameterRow::new("pivot", "Pivot", 0.01..=1.0)
                    .default_value(defaults.pivot)
                    .step(0.001)
                    .decimals(3)
                    .logarithmic(true)
                    .help("Set the brightness that contrast pivots around.")
                    .show(ui, &mut photo.pivot)
                    .edit;
                editor.photo_control(response, |adjustment| adjustment.photo.pivot = photo.pivot);

                let max_ev = crate::photographic::stages::grading::MAX_TONAL_EV;
                let response = ui::ParameterRow::new("photo-shadows", "Shadows", -max_ev..=max_ev)
                    .default_value(defaults.shadows)
                    .unit("EV")
                    .help("Adjust tones below middle grey, with more effect toward black.")
                    .show(ui, &mut photo.shadows)
                    .edit;
                editor.photo_control(response, |adjustment| {
                    adjustment.photo.shadows = photo.shadows
                });

                let response =
                    ui::ParameterRow::new("photo-highlights", "Highlights", -max_ev..=max_ev)
                        .default_value(defaults.highlights)
                        .unit("EV")
                        .help("Adjust tones above middle grey, with more effect toward white.")
                        .show(ui, &mut photo.highlights)
                        .edit;
                editor.photo_control(response, |adjustment| {
                    adjustment.photo.highlights = photo.highlights
                });

                let response =
                    ui::ParameterRow::new("tone-colour-preservation", "Preserve", 0.0..=1.0)
                        .default_value(defaults.tone_colour_preservation)
                        .help(
                            "Restore pre-Tone hue and chroma while keeping the adjusted lightness.",
                        )
                        .show(ui, &mut photo.tone_colour_preservation)
                        .edit;
                editor.photo_control(response, |adjustment| {
                    adjustment.photo.tone_colour_preservation = photo.tone_colour_preservation
                });
            },
        );
        if action.reset {
            editor.photo_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-photo-contrast"), true),
                |adjustment| {
                    adjustment.photo.contrast = defaults.contrast;
                    adjustment.photo.pivot = defaults.pivot;
                    adjustment.photo.tone_colour_preservation = defaults.tone_colour_preservation;
                    adjustment.photo.shadows = defaults.shadows;
                    adjustment.photo.highlights = defaults.highlights;
                },
            );
        }
    }

    fn saturation(
        &self,
        editor: &mut Editor,
        ui: &mut egui::Ui,
        photo: &mut AdjustmentLayerSettings,
    ) {
        let defaults = AdjustmentLayerSettings::default();
        let changed =
            photo.saturation != defaults.saturation || photo.vibrance != defaults.vibrance;
        let (_, action) = ui::section_parameters(
            ui,
            "photo-saturation",
            "Saturation",
            ui::SectionHeader {
                summary: &format!("{:.2} · Vibrance {:+.2}", photo.saturation, photo.vibrance),
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            |ui| {
                let response = ui::ParameterRow::new("saturation", "Saturation", 0.0..=2.0)
                    .default_value(defaults.saturation)
                    .help("0 makes the image grey; 1 leaves overall colour strength unchanged.")
                    .show(ui, &mut photo.saturation)
                    .edit;
                editor.photo_control(response, |adjustment| {
                    adjustment.photo.saturation = photo.saturation
                });
                let response = ui::ParameterRow::new("vibrance", "Vibrance", -1.0..=1.0)
                    .default_value(defaults.vibrance)
                    .help("Boost or mute weaker colours more than already-strong colours.")
                    .show(ui, &mut photo.vibrance)
                    .edit;
                editor.photo_control(response, |adjustment| {
                    adjustment.photo.vibrance = photo.vibrance
                });
            },
        );
        if action.reset {
            editor.photo_control(
                ui::ControlResponse::action(ui.make_persistent_id("reset-photo-saturation"), true),
                |adjustment| {
                    adjustment.photo.saturation = defaults.saturation;
                    adjustment.photo.vibrance = defaults.vibrance;
                },
            );
        }
    }
}
