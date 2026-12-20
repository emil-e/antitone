use super::{Editor, editing::ControlScope, ui};

impl Editor {
    pub(super) fn project_grade_controls(&mut self, ui: &mut egui::Ui) {
        let controls = ui::GradeControls {
            prefix: "project",
            lead: ui::SectionLead::First,
            settings: self.document.project_snapshot().grade,
            editable: !self.interaction_blocked() && !self.dialogs.is_open(),
            picker: None,
        };
        controls.show(ui, |response, change| {
            let Some(mut edit) =
                self.begin_control(response, ControlScope::Project("Project grade"))
            else {
                return;
            };
            let result = edit.try_update(|project| {
                change(&mut project.grade);
                project.grade.validate()
            });
            match result {
                Ok(_) => self.commit_control(edit, response),
                Err(error) => self.status.set(format!("Edit rejected: {error}")),
            }
        });
    }
}
