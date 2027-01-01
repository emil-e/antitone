use super::Negative;
use crate::{
    Error,
    editor::ui,
    processing::{Illumination, Material},
    project::{Photo, Source},
};

impl Negative {
    pub(super) fn material_control(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        mut colour: bool,
    ) {
        let changed = ui
            .add_enabled_ui(!pass.cx.has_modal(), |ui| {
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
                pass.cx.status(format!("Film change rejected: {error}"));
            }
        }
    }

    fn switch_material(&self, material: Material) -> Result<(), Error> {
        let mut edit = self.writer.edit("Film material")?;
        edit.update(|project| project.input.set_material(material))?;
        self.writer.commit(edit)
    }

    pub(super) fn scan_light_controls(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        light: Illumination,
        photos: &[Photo],
    ) {
        let rgb_count = photos
            .iter()
            .filter(|photo| matches!(photo.source, Source::Rgb { .. }))
            .count();
        if rgb_count == 0 {
            self.single_capture_light(ui, pass, "Scan light", light);
        } else if rgb_count == photos.len() {
            ui::section(
                ui,
                "scan-light",
                "Scan light",
                ui::SectionHeader {
                    summary: "",
                    changed: false,
                    reset: None,
                    tool: None,
                    default_open: None,
                },
                |ui| ui.label("RGB (automatic for three-capture scans)"),
            );
        } else {
            self.single_capture_light(ui, pass, "Scan light · single captures", light);
            ui.weak("Three-capture scans use RGB automatically.");
        }
    }

    fn single_capture_light(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        title: &str,
        light: Illumination,
    ) {
        const WHITE: &str = "White light";
        const RGB: &str = "RGB";
        let (source, summary) = match light {
            Illumination::White { temperature } => (WHITE, format!("{WHITE} · {temperature} K")),
            Illumination::NarrowbandRgb {} => (RGB, RGB.to_owned()),
        };
        let changed = light != Illumination::default();
        let editable = !pass.cx.has_modal();
        let (_, action) = ui::section_mixed(
            ui,
            "scan-light",
            title,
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
                                if ui.selectable_value(&mut white, true, WHITE).clicked() {
                                    ui.close();
                                }
                                if ui
                                    .selectable_value(&mut white, false, RGB)
                                    .on_hover_text(
                                        "For scans with red, green and blue LEDs on together.",
                                    )
                                    .clicked()
                                {
                                    ui.close();
                                }
                            },
                        );
                        if white != was_white {
                            self.edit_light(
                                pass,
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
                                pass,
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
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("reset-scan-light"), true),
                Illumination::default(),
            );
        }
    }

    fn edit_light(&self, pass: &ui::Pass<'_>, response: ui::ControlResponse, light: Illumination) {
        pass.project_control(&self.writer, response, "Scan light", None, |project| {
            let scan = project
                .input
                .scan_mut()
                .ok_or(Error::InvalidParameter("Scan light requires Film input"))?;
            scan.illumination = light.validate()?;
            Ok(())
        });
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
    fn changing_material_supersedes_submitted_calibration_but_keeps_the_open_layer_picker() {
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
                editor
                    .document
                    .negative
                    .switch_material(Material::BlackAndWhite {})
                    .unwrap();
            });
            app.pump();
            app.read(|editor| {
                assert!(visit.is_live());
                assert_eq!(editor.test_pick(), Some(PickerCase::Wb.display()));
                assert!(!editor.measurement_pending());
                assert!(editor.picker_task(PickerCase::Dmin).unwrap().is_finished());
                assert_eq!(editor.dmin(), Some(glam::DVec3::splat(0.25)));
            });
        });
    }

    #[test]
    fn submitting_a_colour_pick_in_black_and_white_cannot_change_saved_settings() {
        for case in [PickerCase::FilmWb, PickerCase::Gamma] {
            let mut editor = authored_fixture(&["patches.dng"]);
            editor.set_dmin(Some(glam::DVec3::splat(0.8)));
            with_application(editor, |app| {
                let before = app.enter(|editor, cx| {
                    editor.begin_test_picker(case, cx);
                    editor
                        .document
                        .negative
                        .switch_material(Material::BlackAndWhite {})
                        .unwrap();
                    assert_eq!(editor.test_pick(), Some(case.display()));
                    let patch = Coverage::rectangle(editor.document.view().area().unwrap());
                    editor.set_test_pick_region(Some(patch));
                    editor.apply_pick(cx);
                    editor.history_snapshot()
                });
                app.pump();
                app.read(|editor| {
                    assert!(editor.picker_task(case).unwrap().is_finished());
                    assert!(editor.status.get().contains("requires a colour negative"));
                    assert_eq!(editor.history_snapshot(), before);
                });
            });
        }
    }
}
