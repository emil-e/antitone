use crate::editor::{picking::Display, ui};
use glam::DVec3;

pub(in crate::editor::conversion_ui) mod query;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::editor) use tests::set_dmin;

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

impl super::Negative {
    pub(super) fn film_base_controls(
        &self,
        body: &mut ui::SectionBody<'_>,
        pass: &ui::Pass<'_>,
        dmin: Option<DVec3>,
        can_pick: bool,
        picks: &mut crate::editor::conversion_ui::picks::Picks,
    ) {
        body.lead_action(|ui| self.analyze_roll_control(ui, pass, dmin.is_none()));
        let pick = body.controls(|ui| dmin_control(ui, dmin, can_pick));
        if pick {
            picks.start_dmin(&pass.cx);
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
