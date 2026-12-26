//! An inspector gesture previews until release or replacement. Numeric text
//! remains widget-local: a completed field needs only one instantaneous edit.

use super::{
    Editor, ProjectEdit,
    session::{PhotoTarget, Writer},
    ui,
};
use crate::Error;
use crate::editor::status;

impl ui::Widgets {
    fn begin(
        &self,
        response: ui::ControlResponse,
        writer: &Writer,
        status: &status::Handle,
        label: &'static str,
        target: Option<PhotoTarget>,
    ) -> Option<ProjectEdit> {
        if let Some(edit) = self.take::<ProjectEdit>(response.id) {
            if response.cancelled || !response.enabled {
                return None;
            }
            // Recognize the rest of a displaced press without reacquiring.
            if !writer.owns(&edit) || (response.active && !response.changed) {
                if response.active {
                    self.retain(response.id, edit);
                }
                return None;
            }
            if response.changed {
                return Some(edit);
            }
            // A stationary pointer can release without reporting a final change.
            accept(writer, edit, status);
            return None;
        }
        if !response.enabled || response.cancelled || !response.changed {
            return None;
        }
        writer.begin(label, target).ok()
    }

    fn finish(
        &self,
        edit: ProjectEdit,
        response: ui::ControlResponse,
        writer: &Writer,
        status: &status::Handle,
    ) {
        if response.active {
            self.retain(response.id, edit);
        } else {
            accept(writer, edit, status);
        }
    }
}

impl ui::Pass<'_> {
    pub(in crate::editor) fn project_control(
        &self,
        writer: &Writer,
        response: ui::ControlResponse,
        label: &'static str,
        target: Option<PhotoTarget>,
        change: impl FnOnce(&mut crate::project::Project) -> Result<(), Error>,
    ) {
        let status = self.cx.status_handle();
        let Some(mut edit) = self.widgets.begin(response, writer, &status, label, target) else {
            return;
        };
        if let Err(error) = edit.try_update(change) {
            status.set(format!("Edit rejected: {error}"));
            return;
        }
        self.widgets.finish(edit, response, writer, &status);
    }
}

fn accept(writer: &Writer, edit: ProjectEdit, status: &status::Handle) {
    if let Err(error) = writer.commit(edit) {
        status.set(format!("Edit rejected: {error}"));
    }
}

impl Editor {
    pub(in crate::editor) fn begin_control(
        &self,
        response: ui::ControlResponse,
        label: &'static str,
    ) -> Option<ProjectEdit> {
        let writer = self.document.editing.writer();
        let status = self.status.handle();
        self.widgets.begin(response, &writer, &status, label, None)
    }

    pub(in crate::editor) fn commit_control(
        &self,
        edit: ProjectEdit,
        response: ui::ControlResponse,
    ) {
        self.widgets.finish(
            edit,
            response,
            &self.document.editing.writer(),
            &self.status.handle(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{history::Direction, tests::fixture};

    #[test]
    fn a_new_control_replaces_the_preview_and_the_old_press_cannot_reclaim_it() {
        let editor = fixture();
        let writer = editor.document.editing.writer();
        let pass = editor.test_pass();
        let drag = |id| ui::ControlResponse {
            active: true,
            ..ui::ControlResponse::action(egui::Id::new(id), true)
        };
        let exposure = drag("exposure");
        let colour = drag("colour");
        let original = editor.document.accepted();
        pass.project_control(&writer, exposure, "Exposure", None, |project| {
            project.grade.exposure = 1.;
            Ok(())
        });
        assert_eq!(editor.document.project_snapshot().grade.exposure, 1.);
        pass.project_control(&writer, colour, "Colour", None, |project| {
            project.grade.wb.warmth = 0.3;
            Ok(())
        });
        let preview = editor.document.project_snapshot();
        assert_eq!(preview.grade.exposure, original.project.grade.exposure);
        assert_eq!(preview.grade.wb.warmth, 0.3);
        assert_eq!(editor.document.accepted().project, original.project);
        pass.project_control(&writer, exposure, "Exposure", None, |_| {
            panic!("revoked motion")
        });
        pass.project_control(
            &writer,
            ui::ControlResponse {
                active: false,
                changed: false,
                ..colour
            },
            "Colour",
            None,
            |_| panic!("stationary release"),
        );
        pass.project_control(
            &writer,
            ui::ControlResponse {
                active: false,
                ..exposure
            },
            "Exposure",
            None,
            |_| panic!("revoked release"),
        );
        assert_eq!(editor.document.accepted().project, preview);
        assert_eq!(editor.history_label(Direction::Undo), Some("Colour"));
        editor
            .document
            .editing
            .restore(Direction::Undo)
            .unwrap()
            .unwrap();
        assert_eq!(editor.document.accepted().project, original.project);
        assert_eq!(editor.history_label(Direction::Undo), None);
    }

    #[test]
    fn a_held_control_cannot_start_an_edit_in_a_replacement_document() {
        let mut editor = fixture();
        let response = ui::ControlResponse {
            active: true,
            ..ui::ControlResponse::action(egui::Id::new("exposure"), true)
        };
        let pass = editor.test_pass();
        editor.film_baseline_control(response, |roll| roll.exposure = 1.25);
        drop(pass);
        assert!(editor.editing());

        editor.install_project(editor.document.capture());
        let original = editor.document.accepted();
        for active in [true, false] {
            let _pass = editor.test_pass();
            editor.film_baseline_control(ui::ControlResponse { active, ..response }, |_| {
                panic!("motion or release from the previous document")
            });
        }
        assert!(!editor.editing());
        assert_eq!(editor.document.accepted().project, original.project);
        assert_eq!(editor.history_label(Direction::Undo), None);

        let _pass = editor.test_pass();
        editor.film_baseline_control(
            ui::ControlResponse {
                active: false,
                ..response
            },
            |roll| roll.exposure = 0.75,
        );
        assert_eq!(editor.input().film_baseline().exposure, 0.75);
    }

    #[test]
    fn an_unclaimed_preview_is_discarded_after_a_stationary_pass() {
        let mut editor = fixture();
        let original = editor.document.accepted();
        let response = ui::ControlResponse {
            active: true,
            ..ui::ControlResponse::action(egui::Id::new("exposure"), true)
        };
        let pass = editor.test_pass();
        editor.film_baseline_control(response, |roll| roll.exposure = 1.25);
        drop(pass);

        let pass = editor.test_pass();
        editor.film_baseline_control(
            ui::ControlResponse {
                changed: false,
                ..response
            },
            |_| panic!("a pause should not rewrite a gesture"),
        );
        drop(pass);
        let preview = editor.document.project_snapshot();
        assert_ne!(preview, original.project);
        assert_eq!(editor.document.accepted().project, original.project);
        assert!(editor.editing());

        drop(editor.test_pass());
        assert!(!editor.editing());
        assert_eq!(editor.document.accepted().project, original.project);
        assert!(editor.history_label(Direction::Undo).is_none());
        assert_eq!(editor.document.project_snapshot(), original.project);
    }
}
