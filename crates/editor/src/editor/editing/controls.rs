//! An inspector gesture owns its draft until release. Numeric text remains
//! widget-local: a completed field needs only one instantaneous edit.

use super::{Editor, ProjectEdit, session::Writer, ui};
use crate::Error;
use crate::editor::status;

#[derive(Default)]
pub(in crate::editor) struct Control(Option<Gesture>);

struct Gesture {
    id: egui::Id,
    edit: ProjectEdit,
    seen: bool,
}

impl Control {
    fn begin(
        &mut self,
        response: ui::ControlResponse,
        writer: &Writer,
        status: &status::Handle,
        start: impl FnOnce() -> Result<ProjectEdit, Error>,
    ) -> Option<ProjectEdit> {
        let slot = &mut self.0;
        if let Some(gesture) = slot.as_mut().filter(|gesture| gesture.id == response.id) {
            if response.cancelled || !response.enabled {
                *slot = None;
                return None;
            }
            if response.active && !response.changed {
                gesture.seen = true;
                return None;
            }
            let gesture = slot.take().unwrap();
            if response.changed {
                return Some(gesture.edit);
            }
            // A stationary pointer can release without reporting a final change.
            accept(writer, gesture.edit, status);
            return None;
        }
        if !response.enabled || response.cancelled || !response.changed {
            return None;
        }
        start().ok()
    }

    fn finish(
        &mut self,
        edit: ProjectEdit,
        response: ui::ControlResponse,
        writer: &Writer,
        status: &status::Handle,
    ) {
        if response.active {
            self.0 = Some(Gesture {
                id: response.id,
                edit,
                seen: true,
            });
        } else {
            accept(writer, edit, status);
        }
    }

    pub(in crate::editor) fn project(
        &mut self,
        writer: &Writer,
        status: &status::Handle,
        response: ui::ControlResponse,
        label: &'static str,
        change: impl FnOnce(&mut crate::project::Project) -> Result<(), Error>,
    ) {
        let Some(mut edit) = self.begin(response, writer, status, || writer.edit(label)) else {
            return;
        };
        if let Err(error) = edit.try_update(change) {
            status.set(format!("Edit rejected: {error}"));
            return;
        }
        self.finish(edit, response, writer, status);
    }

    pub(in crate::editor) fn layer(
        &mut self,
        writer: &Writer,
        target: super::session::PhotoTarget,
        (source, layer): (crate::project::SourceId, crate::project::AdjustmentLayerId),
        status: &status::Handle,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut crate::adjustment_layers::AdjustmentLayer),
    ) {
        let Some(mut edit) = self.begin(response, writer, status, || {
            writer.edit_photo("Photo settings", target)
        }) else {
            return;
        };
        let result = edit.try_update(|project| -> Result<(), Error> {
            let source = project.source_mut(source)?;
            source
                .adjustment_layers
                .as_mut()
                .ok_or(Error::InvalidParameter("selected layer is unavailable"))?
                .edit(layer, write)
        });
        if let Err(error) = result {
            status.set(format!("Edit rejected: {error}"));
            return;
        }
        self.finish(edit, response, writer, status);
    }

    pub(in crate::editor) fn begin_pass(&mut self, interrupted: bool) {
        if interrupted {
            self.0 = None;
        } else if let Some(gesture) = &mut self.0 {
            gesture.seen = false;
        }
    }

    pub(in crate::editor) fn end_pass(
        &mut self,
        released: bool,
        writer: &Writer,
        status: &status::Handle,
    ) {
        // A tab, disclosure or fullscreen transition may hide the owning widget.
        // A release in that very pass still completes the last visible adjustment.
        if let Some(gesture) = self.0.take_if(|gesture| !gesture.seen)
            && released
        {
            accept(writer, gesture.edit, status);
        }
    }
}

fn accept(writer: &Writer, edit: ProjectEdit, status: &status::Handle) {
    if let Err(error) = writer.commit(edit) {
        status.set(format!("Edit rejected: {error}"));
    }
}

impl Editor {
    pub(in crate::editor) fn begin_control(
        &mut self,
        response: ui::ControlResponse,
        label: &'static str,
    ) -> Option<ProjectEdit> {
        let writer = self.document.editing.writer();
        let status = self.status.handle();
        self.document
            .control
            .begin(response, &writer, &status, || writer.edit(label))
    }

    pub(in crate::editor) fn commit_control(
        &mut self,
        edit: ProjectEdit,
        response: ui::ControlResponse,
    ) {
        self.document.control.finish(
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
    fn hiding_the_owner_drops_the_draft_unless_the_same_pass_released_it() {
        for (interrupted, released) in [(false, false), (true, true), (false, true)] {
            let mut editor = fixture();
            let original = editor.document.accepted();
            let response = ui::ControlResponse {
                active: true,
                ..ui::ControlResponse::action(egui::Id::new("exposure"), true)
            };
            editor.begin_control_pass(false);
            editor.film_baseline_control(response, |roll| roll.exposure = 1.25);
            editor.end_control_pass(false);

            editor.begin_control_pass(false);
            editor.film_baseline_control(
                ui::ControlResponse {
                    changed: false,
                    ..response
                },
                |_| panic!("a pause should not rewrite a gesture"),
            );
            editor.end_control_pass(false);
            let preview = editor.document.project_snapshot();
            assert_ne!(preview, original.project);
            assert_eq!(editor.document.accepted().project, original.project);
            assert!(editor.editing());

            editor.begin_control_pass(interrupted);
            editor.end_control_pass(released);
            assert!(!editor.editing());
            let accepted = editor.document.accepted();
            if released && !interrupted {
                assert_eq!(accepted.project, preview);
                assert!(editor.history_label(Direction::Undo).is_some());
            } else {
                assert_eq!(accepted.project, original.project);
                assert!(editor.history_label(Direction::Undo).is_none());
            }
            assert_eq!(editor.document.project_snapshot(), accepted.project);
        }
    }
}
