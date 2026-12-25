//! Photo grading consumes the current layer, independently of the Layers panel.
use super::{adjustment_layers::SelectedLayer, editing::controls::Control, status, ui};

/// Returns whether the user requested a white balance pick.
pub(super) fn show(
    ui: &mut egui::Ui,
    control: &mut Control,
    selected: Option<SelectedLayer>,
    status: &status::Handle,
) -> bool {
    let adjustment = selected.as_ref().map(|layer| layer.adjustment);
    let editable =
        ui.is_enabled() && adjustment.is_some_and(|layer| layer.enabled && layer.strength > 0.);
    let controls = ui::GradeControls {
        prefix: "photo",
        lead: ui::SectionLead::Following,
        settings: adjustment.map(|layer| layer.grade).unwrap_or_default(),
        editable,
        picker: Some(ui::white_balance_picker(editable)),
    };
    let id = selected.as_ref().map(|layer| (layer.photo, layer.id));
    ui.push_id(id, |ui| {
        controls.show(ui, |response, change| {
            if let Some(layer) = &selected {
                layer.edit(control, status, response, |layer| change(&mut layer.grade));
            }
        })
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adjustment_layers::AdjustmentLayer,
        editor::{
            Document, adjustment_layers::Layers, editing::session::Editing, history::Direction,
            tool::ToolHost, viewer::Browser,
        },
        grade::GradeSettings,
        project::Source,
    };
    use egui_kittest::{Harness, kittest::Queryable};
    use std::cell::Cell;

    #[test]
    fn standalone_photo_grading_edits_the_selected_layer_and_requests_a_pick() {
        let mut document = Document::default();
        let mut source = Source::new("photo.dng".into());
        let stack = source.adjustment_layers.as_mut().unwrap();
        let id = stack
            .add(
                "Light".into(),
                AdjustmentLayer::global(GradeSettings {
                    exposure: 1.25,
                    ..Default::default()
                }),
            )
            .unwrap();
        let photo = document.register(source).unwrap();
        let editing = Editing::new(document).unwrap();
        let mut viewer = Browser::new(editing.reader(), Default::default(), None);
        viewer.reset(Some(photo));
        let host = ToolHost::default();
        let layers = Layers::new(viewer.handle(), editing.writer(), host.handle());
        let status = status::Status::default();
        let mut control = Control::default();
        let picks = Cell::new(0);
        let mut h = Harness::builder()
            .with_size(egui::vec2(340., 900.))
            .build_ui(|ui| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                ui::inspector_spacing(ui);
                control.begin_pass(ui.input(ui::control_interrupted));
                if show(ui, &mut control, layers.selected(), &status.handle()) {
                    picks.set(picks.get() + 1);
                }
                let released = ui.input(|input| input.pointer.primary_released());
                control.end_pass(released, &editing.writer(), &status.handle());
            });

        let before = editing.accepted();
        h.get_by_label("Reset Exposure").click();
        h.step();
        let selected = layers.selected().unwrap();
        assert_eq!(selected.id, id);
        assert_eq!(selected.adjustment.grade.exposure, 0.);
        assert_ne!(before.project, editing.accepted().project);
        assert_eq!(picks.get(), 0);

        h.get_by_label("Pick neutral for white balance").click();
        h.step();
        assert_eq!(picks.get(), 1);
        assert!(!editing.busy());
        editing.restore(Direction::Undo).unwrap().unwrap();
        assert_eq!(editing.accepted().project, before.project);
    }
}
