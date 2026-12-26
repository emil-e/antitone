use super::{Editor, Error, ui};
use crate::processing::{Illumination, Material};

impl Editor {
    pub(super) fn material_control(&mut self, ui: &mut egui::Ui, mut colour: bool) {
        let changed = ui
            .add_enabled_ui(!self.interaction_blocked(), |ui| {
                ui::Segments {
                    choices: &[
                        (true, ui::Icon::Colour, "Colour"),
                        (false, ui::Icon::Monochrome, "B&W"),
                    ],
                    height: ui::INSPECTOR_ROW_HEIGHT,
                    layout: ui::SegmentLayout::Fill,
                }
                .show(ui, &mut colour)
                .changed()
            })
            .inner;
        ui.weak("Switching resets gamma, its balance, toe and shoulder.");
        if changed {
            let material = if colour {
                Material::default()
            } else {
                Material::BlackAndWhite {}
            };
            if let Err(error) = self.switch_material(material) {
                self.status.set(format!("Film change rejected: {error}"));
            }
        }
    }

    fn switch_material(&mut self, material: Material) -> Result<(), Error> {
        let mut edit = self.edit_project("Film material")?;
        edit.update(|project| project.input.set_material(material))?;
        self.commit_project(edit)?;
        self.retire_film_measurements();
        Ok(())
    }

    // Keep the visit, navigation and native development. Only measurements tied
    // to the old conversion lose their right to publish.
    pub(in crate::editor) fn retire_film_measurements(&mut self) {
        self.document.gamma_pivot.retire_gesture();
        self.document.visit.conversion = Default::default();
        self.document.visit.picker.dismiss();
        self.document.auto_orient = None;
    }

    pub(super) fn scan_light_controls(&mut self, ui: &mut egui::Ui, light: Illumination) {
        const WHITE: &str = "White light";
        const RGB: &str = "Narrowband RGB";
        let (source, summary) = match light {
            Illumination::White { temperature } => (WHITE, format!("{WHITE} · {temperature} K")),
            Illumination::NarrowbandRgb {} => (RGB, RGB.to_owned()),
        };
        let changed = light != Illumination::default();
        let editable = !self.interaction_blocked();
        let (_, action) = ui::section_mixed(
            ui,
            "scan-light",
            "Scan light",
            ui::SectionHeader {
                summary: &summary,
                changed,
                reset: Some(changed && editable),
                tool: None,
                default_open: Some(false),
            },
            ui::SectionLead::Following,
            |body| {
                body.controls(|ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        let was_white = matches!(light, Illumination::White { .. });
                        let mut white = was_white;
                        let selection = ui::labelled_inspector_dropdown(
                            ui,
                            "light-source",
                            "Light source",
                            source,
                            |ui| {
                                for (value, label) in [(true, WHITE), (false, RGB)] {
                                    if ui.selectable_value(&mut white, value, label).clicked() {
                                        ui.close();
                                    }
                                }
                            },
                        );
                        if white != was_white {
                            self.edit_light(
                                ui::ControlResponse::action(selection.response.id, true),
                                if white {
                                    Illumination::default()
                                } else {
                                    Illumination::NarrowbandRgb {}
                                },
                            );
                        }
                    });
                });
                if let Illumination::White { temperature } = light {
                    body.parameters(|ui| {
                        ui.add_enabled_ui(editable, |ui| {
                            let mut value = f64::from(temperature);
                            let range = f64::from(Illumination::MIN_TEMPERATURE)
                                ..=f64::from(Illumination::MAX_TEMPERATURE);
                            let response =
                                ui::ParameterRow::new("scan-temperature", "Temperature", range)
                                    .default_value(f64::from(Illumination::DEFAULT_TEMPERATURE))
                                    .step(10.)
                                    .decimals(0)
                                    .unit("K")
                                    .show(ui, &mut value)
                                    .edit;
                            self.edit_light(
                                response,
                                Illumination::White {
                                    temperature: value.round() as u16,
                                },
                            );
                        });
                    });
                }
            },
        );
        if action.reset {
            self.edit_light(
                ui::ControlResponse::action(ui.make_persistent_id("reset-scan-light"), true),
                Illumination::default(),
            );
        }
    }

    fn edit_light(&mut self, response: ui::ControlResponse, light: Illumination) {
        let Some(mut edit) = self.begin_control(response, "Scan light") else {
            return;
        };
        let result = edit.try_update(|project| {
            let scan = project
                .input
                .scan_mut()
                .ok_or(Error::InvalidParameter("Scan light requires Film input"))?;
            scan.illumination = light.validate()?;
            Ok::<_, Error>(())
        });
        if let Err(error) = result {
            self.status
                .set(format!("Scan light edit rejected: {error}"));
            return;
        }
        self.retire_film_measurements();
        self.commit_control(edit, response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::test_support::with_application,
        coverage::Coverage,
        editor::{PickerCase, tests::authored_fixture},
    };

    #[test]
    fn changing_material_retires_submitted_calibration_and_open_layer_wb_in_the_same_visit() {
        let mut editor = authored_fixture(&["patches.dng"]);
        editor.set_dmin(Some(glam::DVec3::splat(0.25)));
        let visit = editor.visit_lifetime();
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.start_dmin_pick(cx);
                let patch = Coverage::rectangle(editor.document.view().area().unwrap());
                editor.set_test_pick_region(Some(patch));
                editor.apply_pick(cx);
                assert!(!editor.picking());
                editor.begin_test_picker(PickerCase::Wb, cx);
                assert!(editor.picking());
                editor.switch_material(Material::BlackAndWhite {}).unwrap();
            });
            app.pump();
            app.read(|editor| {
                assert!(visit.is_live());
                assert!(!editor.picking() && !editor.measurement_pending());
                assert!(editor.picker_task(PickerCase::Dmin).is_none());
                assert!(editor.picker_task(PickerCase::Wb).unwrap().is_finished());
            });
        });
    }
}
