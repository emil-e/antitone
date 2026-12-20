use super::{Editor, Target, UiContext, ui};
use crate::adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage};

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
                            editor
                                .status
                                .set(format!("Adjustment edit rejected: {error}"));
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
        let controls = ui::GradeControls {
            prefix: "photo",
            lead: ui::SectionLead::Following,
            settings: self.adjustment.map(|layer| layer.grade).unwrap_or_default(),
            editable: effective && editor.adjustment_layer_actions_available(),
            picker: Some(ui::white_balance_picker(
                effective && editor.photo_pick_available(),
            )),
        };
        let id = (editor.document.visit.current_source, self.target);
        let pick = ui
            .push_id(id, |ui| {
                controls.show(ui, |response, change| {
                    editor.photo_control(response, |layer| change(&mut layer.grade));
                })
            })
            .inner;
        if pick && editor.prepare_tool() {
            editor.retain_photo_interaction(cx.spawn(crate::editor::white_balance::pick_layer));
        }
    }
}
