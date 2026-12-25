use super::{
    editing::{controls::Control, session::Writer},
    status, ui,
};

pub(super) fn show(
    ui: &mut egui::Ui,
    control: &mut Control,
    writer: &Writer,
    status: &status::Handle,
) {
    let Ok(project) = writer.reader().effective() else {
        return;
    };
    let controls = ui::GradeControls {
        prefix: "project",
        lead: ui::SectionLead::First,
        settings: project.grade,
        editable: ui.is_enabled(),
        picker: None,
    };
    controls.show(ui, |response, change| {
        control.project(writer, status, response, "Project grade", |project| {
            change(&mut project.grade);
            project.grade.validate()?;
            Ok(())
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{
        Document, editing::session::Editing, history::Direction, ui::test_support::pointer,
    };
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use std::cell::Cell;

    #[test]
    fn standalone_project_grading_previews_cancels_and_commits_one_gesture() {
        let editing = Editing::new(Document::default()).unwrap();
        let writer = editing.writer();
        let status = status::Status::default();
        let mut control = Control::default();
        let enabled = Cell::new(true);
        let mut h = Harness::builder()
            .with_size(egui::vec2(340., 900.))
            .build_ui(|ui| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                ui::inspector_spacing(ui);
                if !enabled.get() {
                    ui.disable();
                }
                control.begin_pass(ui.input(ui::control_interrupted));
                show(ui, &mut control, &writer, &status.handle());
                let released = ui.input(|input| input.pointer.primary_released());
                control.end_pass(released, &writer, &status.handle());
            });

        let initial = editing.accepted();
        let slider = h.get_by_role_and_label(Role::Slider, "Exposure").rect();
        let start = slider.center();
        let end = start + egui::vec2(slider.width() * 0.25, 0.);
        for cancel in [true, false] {
            h.input_mut().events.extend(pointer(start, true));
            h.step();
            h.hover_at(end);
            h.step();
            h.step();
            let preview = editing.effective();
            assert!(preview.grade.exposure > initial.project.grade.exposure);
            assert_eq!(editing.accepted().project, initial.project);
            assert_eq!(
                h.get_by_role_and_label(Role::SpinButton, "Exposure")
                    .accesskit_node()
                    .numeric_value(),
                Some(preview.grade.exposure)
            );

            if cancel {
                h.key_press(egui::Key::Escape);
                h.step();
                assert_eq!(editing.effective(), initial.project);
            }
            h.input_mut().events.extend(pointer(end, false));
            h.step();
            assert!(!editing.busy());
            if cancel {
                assert_eq!(editing.accepted().project, initial.project);
                assert!(editing.label(Direction::Undo).is_none());
            } else {
                assert_eq!(editing.accepted().project, preview);
            }
        }

        enabled.set(false);
        h.step();
        let reset = h.get_by_label("Reset Exposure");
        assert!(reset.accesskit_node().is_disabled());
        reset.click();
        h.step();
        assert_ne!(editing.accepted().project.grade, initial.project.grade);
        editing.restore(Direction::Undo).unwrap().unwrap();
        assert_eq!(editing.accepted().project, initial.project);
        assert!(editing.label(Direction::Undo).is_none());
    }
}
