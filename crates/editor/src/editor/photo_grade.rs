//! Photo grading consumes the current layer, independently of the Layers panel.
use super::{Editor, UiContext, adjustment_layers::Target, ui};

impl Editor {
    pub(super) fn photo_grade_controls(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let selected = self.document.visit.adjustment_layers.selected();
        let adjustment = selected.map(|selected| selected.adjustment);
        let effective = adjustment.is_some_and(|layer| layer.enabled && layer.strength > 0.);
        let controls = ui::GradeControls {
            prefix: "photo",
            lead: ui::SectionLead::Following,
            settings: adjustment.map(|layer| layer.grade).unwrap_or_default(),
            editable: effective && !self.workspace_input.is_blocked(),
            picker: Some(ui::white_balance_picker(
                effective && self.photo_pick_available(),
            )),
        };
        let target = selected.map_or(Target::None, |layer| Target::Layer(layer.id));
        let id = (self.document.view().id(), target);
        let pick = ui
            .push_id(id, |ui| {
                controls.show(ui, |response, change| {
                    self.photo_control(response, |layer| change(&mut layer.grade));
                })
            })
            .inner;
        if pick && self.prepare_tool() {
            let wb = self.white_balance();
            let selection = self.document.visit.adjustment_layers.hold_selection();
            self.retain_photo_interaction(
                self.context(cx)
                    .spawn(async move |cx| wb.pick_layer(&cx, selection).await),
            );
        }
    }

    pub(super) fn photo_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut crate::adjustment_layers::AdjustmentLayer),
    ) {
        if let Some(selected) = self.document.visit.adjustment_layers.selected() {
            self.document.visit.grade_control.layer(
                &self.document.editing.writer(),
                self.document.view().edit_target(),
                (selected.photo, selected.id),
                &self.status.handle(),
                response,
                write,
            );
        }
    }
}
