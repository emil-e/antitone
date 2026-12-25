use super::{Control, Layers, SelectedLayer};
use crate::{
    adjustment_layers::AdjustmentLayerCoverage,
    editor::{context::Context, status, ui},
};

impl SelectedLayer {
    pub(in crate::editor) fn edit(
        &self,
        control: &mut Control,
        status: &status::Handle,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut crate::adjustment_layers::AdjustmentLayer),
    ) {
        control.layer(
            &self.writer,
            self.target.clone(),
            (self.photo, self.id),
            status,
            response,
            write,
        );
    }
}

impl Layers {
    pub(in crate::editor) fn begin_pass(&mut self, interrupted: bool) {
        self.control.begin_pass(interrupted);
    }

    pub(in crate::editor) fn end_pass(&mut self, released: bool, status: &status::Handle) {
        self.control.end_pass(released, &self.stack.writer, status);
    }

    pub(super) fn mask_controls(
        &mut self,
        body: &mut ui::SectionBody<'_>,
        available: bool,
        cx: &Context<'_>,
    ) {
        let Some(selected) = self.selected() else {
            return;
        };
        let id = selected.id;
        let adjustment = selected.adjustment;
        let control_id = ("mask-input", Some(selected.photo), super::Target::Layer(id));
        let status = cx.status_handle();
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
                selected.edit(
                    &mut self.control, &status, response,
                    |layer| layer.strength = strength,
                );

                if let AdjustmentLayerCoverage::Radial { mut feather, .. } = adjustment.mask {
                    let response = ui
                        .add_enabled_ui(editable && adjustment.strength > 0., |ui| {
                            ui::ParameterRow::new("feather", "Feather", 0.0..=1.0)
                                .default_value(super::mask::DEFAULT_RADIAL_FEATHER)
                                .help("Soften the oval's edge; 0 is hard, 1 fades across the full radius.")
                                .show(ui, &mut feather)
                                .edit
                        })
                        .inner;
                    selected.edit(
                        &mut self.control, &status, response,
                        |adjustment| {
                            if let AdjustmentLayerCoverage::Radial { feather: value, .. } = &mut adjustment.mask {
                                *value = feather;
                            }
                        },
                    );
                }
            });
        });

        if adjustment.mask != (AdjustmentLayerCoverage::Global {}) {
            let mut invert = adjustment.invert;
            let mut show = self.show_coverage();
            body.controls(|ui| {
                ui.add_enabled_ui(available, |ui| {
                    ui::icons::row_at(ui, ui::INSPECTOR_ROW_HEIGHT, |ui| {
                        let response = ui.add_enabled(
                            adjustment.enabled && adjustment.strength > 0.,
                            egui::Checkbox::new(&mut invert, "Invert mask"),
                        );
                        if response.changed()
                            && let Err(error) = self.stack.edit("Adjustment layers", |layers| {
                                layers.edit(id, |layer| layer.invert = invert)
                            })
                        {
                            cx.status(format!("Adjustment edit rejected: {error}"));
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
                                self.focus_layer_list(ui, cx);
                                self.set_show_coverage(show);
                            }
                        });
                    });
                });
            });
        }
    }
}
