use crate::{
    application::UiContext,
    color::Balance,
    coverage::Coverage,
    editor::{Editor, measurement, picking::Display, source, ui},
    processing::{FilmInterpretation, Material},
};
use glam::DVec3;

mod query;

#[cfg(test)]
mod tests;

pub(in crate::editor) const DMIN: Display = Display {
    guidance: "Click or drag over unexposed film.",
    ..Display::sample("Dmin")
};
pub(in crate::editor) const GAMMA: Display = Display {
    guidance: "Click or drag over a neutral patch denser than film base.",
    help: Some("Click a neutral patch denser than film base, or drag over it and choose Apply."),
    ..Display::sample("Gamma balance")
};
pub(in crate::editor) const GAMMA_PICK_LABEL: &str = "Set gamma balance from neutral patch";

impl Editor {
    pub(super) fn film_base_controls(
        &mut self,
        body: &mut ui::SectionBody<'_>,
        cx: &UiContext<'_, Self>,
        dmin: Option<DVec3>,
        can_pick: bool,
    ) {
        body.lead_action(|ui| self.analyze_roll_control(ui, cx, dmin.is_none()));
        let pick = body.controls(|ui| dmin_control(ui, dmin, can_pick));
        if pick {
            self.start_dmin_pick(cx);
        }
    }

    fn analyze_roll_control(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        uncalibrated: bool,
    ) {
        let active = self.document.analysis.is_active();
        let (label, help) = if active && self.tool_start_available() {
            (
                "Close review",
                "Exit analysis without applying the proposal.",
            )
        } else if self.input().is_black_and_white() {
            (
                "Analyze roll…",
                "Set film base and exposure from the roll. If clear film is scarce, estimate Dmin from picture shadows.",
            )
        } else {
            (
                "Analyze roll…",
                "Set film base, gamma balance, white balance and exposure from the roll. If clear film is scarce, estimate Dmin from picture shadows.",
            )
        };
        let enabled = self.tool_start_available() && self.document.view().id().is_some();
        let manual = (!active).then_some(ui::SectionTool {
            icon: ui::Icon::Edit,
            name: "Set picture area for roll",
            help: "Draw one picture area for all scans if Analyze misses the picture or includes borders.",
            enabled,
        });
        let (launch, edit) = ui::InspectorAction::new(label, help)
            .with_icon(ui::Icon::Analyze, label)
            .enabled(enabled)
            .show_split(
                ui,
                enabled && uncalibrated && !self.has_hosted_tool(),
                manual,
            );
        if launch.clicked() {
            if active {
                self.end_tool();
            } else {
                self.request_analysis(cx);
            }
        } else if edit.is_some_and(|button| button.clicked()) {
            self.request_manual_analysis(cx);
        }
    }
}

fn dmin_control(ui: &mut egui::Ui, rgb: Option<DVec3>, enabled: bool) -> bool {
    ui.push_id("dmin", |ui| {
        let pick = ui::labelled_row_at(
            ui,
            ui::INSPECTOR_ROW_HEIGHT,
            "Dmin (film base)",
            Some("Measure an unexposed area of film base."),
            |ui, _| {
                let pick = ui::icons::button_at(
                    ui,
                    ui::Icon::Pick,
                    enabled,
                    "Pick Dmin (film base)",
                    "Measure an unexposed area of film base.",
                    ui::INSPECTOR_ROW_HEIGHT,
                )
                .clicked();
                if let Some(rgb) = rgb {
                    let height = ui::INSPECTOR_ROW_HEIGHT * (2. / 3.);
                    let response = egui::color_picker::show_color(
                        ui,
                        reference_swatch(rgb),
                        egui::vec2(2. * height, height),
                    );
                    ui.painter().rect_stroke(
                        response.rect,
                        0.,
                        ui.visuals().widgets.noninteractive.bg_stroke,
                        egui::StrokeKind::Inside,
                    );
                    response.on_hover_text("Approximate camera RGB preview.");
                } else {
                    ui.weak("Not measured");
                }
                pick
            },
        )
        .inner;

        if let Some(rgb) = rgb {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!(
                        "R {:.6}   G {:.6}   B {:.6}",
                        rgb.x, rgb.y, rgb.z
                    ))
                    .small(),
                )
                .truncate(),
            );
        }
        pick
    })
    .inner
}

fn reference_swatch(rgb: DVec3) -> egui::Color32 {
    // Peak-channel Reinhard with one stop of preview gain. A common scale preserves
    // camera-channel ratios; there is no source profile attached to a roll anchor.
    let display = (rgb / (0.5 + rgb.max_element())).as_vec3();
    egui::Rgba::from_rgb(display.x, display.y, display.z).into()
}

impl Editor {
    pub(in crate::editor) fn start_dmin_pick(&mut self, cx: &UiContext<'_, Self>) {
        let ui = self.context(cx);
        let pick = self.document.visit.picker.pick(&ui, DMIN);
        self.document.visit.conversion.dmin = cx.spawn(move |cx| async move {
            let Some(region) = pick.await else { return };
            let source = cx.read(Editor::source_capture);
            let Some((value, _)) = measure_reference(&cx, &ui, DMIN, region, source).await else {
                return;
            };
            cx.update(|editor| {
                if let Err(error) = set_dmin(editor, value) {
                    editor.status.set(error);
                }
            });
        });
        if self.document.visit.conversion.dmin.is_none() {
            self.status.set("Application stopped");
        }
    }

    pub(in crate::editor) fn start_gamma_pick(&mut self, cx: &UiContext<'_, Self>) {
        let ui = self.context(cx);
        let pick = self.document.visit.picker.pick(&ui, GAMMA);
        self.document.visit.conversion.gamma = cx.spawn(move |cx| async move {
            let Some(region) = pick.await else { return };
            let (source, reader) =
                cx.read(|editor| (editor.source_capture(), editor.document.editing.reader()));
            let project = match reader.effective() {
                Ok(project) => project,
                Err(error) => {
                    ui.status(error.to_string());
                    return;
                }
            };
            let Some(negative) = project.input.negative_input() else {
                ui.status("Measure Dmin before picking gamma balance");
                return;
            };
            let Some(light) = negative.illumination() else {
                ui.status("Gamma balance requires a colour negative");
                return;
            };
            let calibration = negative.calibration;
            let Some((patch, matrix)) = measure_reference(&cx, &ui, GAMMA, region, source).await
            else {
                return;
            };
            cx.update(|editor| {
                let result = query::span_balance(patch, calibration, light, matrix)
                    .map_err(|error| error.to_string())
                    .and_then(|balance| set_gamma_balance(editor, calibration.dmin, balance));
                if let Err(error) = result {
                    editor.status.set(format!("Pick rejected: {error}"));
                }
            });
        });
        if self.document.visit.conversion.gamma.is_none() {
            self.status.set("Application stopped");
        }
    }
}

async fn measure_reference(
    cx: &UiContext<'_, Editor>,
    ui: &crate::editor::context::Context<'_>,
    display: Display,
    region: Coverage,
    source: source::Capture,
) -> Option<(DVec3, glam::DMat3)> {
    let gpu = cx.read(|editor| editor.gpu.clone());
    #[cfg(test)]
    let gate = cx.read(|editor| editor.document.visit.measurement_gate.borrow().clone());
    measurement::run(ui, display.label, async move {
        let context = source.capture()?.await?;
        let field = context
            .correction
            .gpu()
            .map_err(|error| error.to_string())?;
        measurement::query(
            #[cfg(test)]
            gate,
            move |cancelled| {
                let gpu = measurement::query_gpu(gpu.as_ref())?;
                query::reference(gpu, &context.source, field, region, &|| {
                    cancelled.is_cancelled()
                })
                .map(|sample| (sample, context.source.camera_to_ap1()))
            },
        )
        .await
    })
    .await
}

fn set_gamma_balance(editor: &mut Editor, dmin: DVec3, balance: Balance) -> Result<(), String> {
    let mut edit = editor
        .edit_project("Set gamma balance from patch")
        .map_err(|error| error.to_string())?;
    edit.try_update(|project| {
        let Some(FilmInterpretation::Negative {
            dmin: Some(current_dmin),
            material: Material::Colour { gamma_balance },
            ..
        }) = project.input.film_interpretation_mut()
        else {
            return Err(crate::Error::InvalidParameter(
                "Gamma balance requires a measured film base",
            ));
        };
        if *current_dmin != dmin {
            return Err(crate::Error::InvalidParameter(
                "Film base changed during gamma balance pick",
            ));
        }
        *gamma_balance = balance;
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    editor
        .commit_project(edit)
        .map_err(|error| error.to_string())?;
    editor.status.set("Gamma balance set");
    Ok(())
}

pub(in crate::editor) fn set_dmin(editor: &mut Editor, value: DVec3) -> Result<(), String> {
    let mut draft = editor
        .edit_project("Calibration pick")
        .map_err(|error| error.to_string())?;
    let was_calibrated = editor.calibration().is_some();
    draft
        .try_update(|project| {
            let Some(FilmInterpretation::Negative { dmin, .. }) =
                project.input.film_interpretation_mut()
            else {
                return Err(crate::Error::InvalidParameter(
                    "Film base picks require a negative input",
                ));
            };
            *dmin = Some(value);
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    editor
        .commit_project(draft)
        .map_err(|error| error.to_string())?;

    if !was_calibrated && editor.calibration().is_some() {
        editor.document.view().set_source(false);
    }
    editor.status.set("Dmin measured");
    Ok(())
}
