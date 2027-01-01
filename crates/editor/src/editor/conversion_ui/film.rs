use super::Negative;
use crate::{
    Error,
    editor::ui,
    processing::{CaptureSetup, Material},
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

    pub(super) fn capture_setup_controls(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        setup: CaptureSetup,
        photos: &[Photo],
    ) {
        let rgb_count = photos
            .iter()
            .filter(|photo| matches!(photo.source, Source::Rgb { .. }))
            .count();
        if rgb_count == 0 {
            self.single_capture_setup(ui, pass, "Capture Setup", setup);
        } else if rgb_count == photos.len() {
            ui::section(
                ui,
                "capture-setup",
                "Capture Setup",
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
            self.single_capture_setup(ui, pass, "Capture Setup · single captures", setup);
            ui.weak("Three-capture scans use RGB automatically.");
        }
    }

    fn single_capture_setup(
        &self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        title: &str,
        setup: CaptureSetup,
    ) {
        let mut scanner = matches!(
            setup,
            CaptureSetup::ScannerWhite {} | CaptureSetup::ScannerRgb {}
        );
        let mut rgb = matches!(
            setup,
            CaptureSetup::CameraRgb {} | CaptureSetup::ScannerRgb {}
        );
        let device = if scanner { "Scanner" } else { "Camera" };
        let light = if rgb { "RGB" } else { "White" };
        let summary = match setup {
            CaptureSetup::CameraWhite { temperature } => {
                format!("{device} · {light} · {temperature} K")
            }
            _ => format!("{device} · {light}"),
        };
        let changed = setup != CaptureSetup::default();
        let editable = !pass.cx.has_modal();
        let (_, action) = ui::section_mixed(
            ui,
            "capture-setup",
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
                        let device = setup_dropdown(
                            ui,
                            "Device",
                            &mut scanner,
                            ("Camera", "Film photographed with a camera."),
                            ("Scanner", "Film digitized with a film or flatbed scanner."),
                        );
                        let rgb_help = if scanner {
                            "The scanner uses red, green and blue light separately."
                        } else {
                            "Red, green and blue LEDs are on together in one exposure."
                        };
                        let light = setup_dropdown(
                            ui,
                            "Light",
                            &mut rgb,
                            ("White", "A white light source illuminates the film."),
                            ("RGB", rgb_help),
                        );
                        if let Some(id) = device.or(light) {
                            let next = match (scanner, rgb) {
                                (false, false) => CaptureSetup::default(),
                                (false, true) => CaptureSetup::CameraRgb {},
                                (true, false) => CaptureSetup::ScannerWhite {},
                                (true, true) => CaptureSetup::ScannerRgb {},
                            };
                            self.edit_setup(pass, ui::ControlResponse::action(id, true), next);
                        }
                    });
                });
                if let CaptureSetup::CameraWhite { temperature } = setup {
                    body.parameters(|ui| {
                        ui.add_enabled_ui(editable, |ui| {
                            let mut value = f64::from(temperature);
                            let range = f64::from(CaptureSetup::MIN_TEMPERATURE)
                                ..=f64::from(CaptureSetup::MAX_TEMPERATURE);
                            let response =
                                ui::ParameterRow::new("scan-temperature", "Temperature", range)
                                    .intrinsic_label()
                                    .default_value(f64::from(CaptureSetup::DEFAULT_TEMPERATURE))
                                    .step(10.)
                                    .decimals(0)
                                    .unit("K")
                                    .show(ui, &mut value)
                                    .edit;
                            self.edit_setup(
                                pass,
                                response,
                                CaptureSetup::CameraWhite {
                                    temperature: value.round() as u16,
                                },
                            );
                        });
                    });
                }
            },
        );
        if action.reset {
            self.edit_setup(
                pass,
                ui::ControlResponse::action(ui.make_persistent_id("reset-capture-setup"), true),
                CaptureSetup::default(),
            );
        }
    }

    fn edit_setup(&self, pass: &ui::Pass<'_>, response: ui::ControlResponse, setup: CaptureSetup) {
        pass.project_control(&self.writer, response, "Capture Setup", None, |project| {
            let scan = project
                .input
                .scan_mut()
                .ok_or(Error::InvalidParameter("Capture setup requires Film input"))?;
            scan.capture_setup = setup.validate()?;
            Ok(())
        });
    }
}

fn setup_dropdown(
    ui: &mut egui::Ui,
    name: &str,
    value: &mut bool,
    first: (&str, &str),
    second: (&str, &str),
) -> Option<egui::Id> {
    let previous = *value;
    let selected = if previous { second.0 } else { first.0 };
    let choice = ui::labelled_inspector_dropdown(ui, name, name, selected, |ui| {
        for (next, (label, help)) in [(false, first), (true, second)] {
            if ui
                .selectable_value(value, next, label)
                .on_hover_text(help)
                .clicked()
            {
                ui.close();
            }
        }
    });
    (*value != previous).then_some(choice.response.id)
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
