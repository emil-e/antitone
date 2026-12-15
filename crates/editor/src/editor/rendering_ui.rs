use super::{Editor, UiContext, editing::ControlScope, ui};

mod target;
mod texture;

const CONTROL_SCOPE: ControlScope = ControlScope::Project("Rendering settings");

impl Editor {
    pub(super) fn rendering_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let show_texture = self.input().capabilities().grain;
        if show_texture {
            self.film_texture_controls(ui);
        }
        let lut_lead = if show_texture {
            ui::SectionLead::Following
        } else {
            ui::SectionLead::First
        };
        self.colour_treatment_controls(ui, cx, lut_lead);
        self.preview_target_controls(ui);
    }
}
