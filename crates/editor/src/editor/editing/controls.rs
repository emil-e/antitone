//! An inspector gesture owns its draft until release. Numeric text remains
//! widget-local: a completed field needs only one instantaneous edit.

use super::{Editor, ProjectEdit, ui};

pub(in crate::editor) struct Gesture {
    id: egui::Id,
    edit: ProjectEdit,
    seen: bool,
}

#[derive(Clone, Copy)]
pub(in crate::editor) enum ControlScope {
    Project(&'static str),
    CurrentPhoto(&'static str),
}

impl ControlScope {
    fn slot(self, editor: &mut Editor) -> &mut Option<Gesture> {
        match self {
            Self::Project(_) => &mut editor.document.control,
            Self::CurrentPhoto(_) => &mut editor.document.visit.control,
        }
    }
}

impl Editor {
    pub(in crate::editor) fn begin_control(
        &mut self,
        response: ui::ControlResponse,
        scope: ControlScope,
    ) -> Option<ProjectEdit> {
        let slot = scope.slot(self);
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
            self.accept_control(gesture.edit);
            return None;
        }
        if !response.enabled || response.cancelled || !response.changed {
            return None;
        }
        match scope {
            ControlScope::Project(label) => self.edit_project(label),
            ControlScope::CurrentPhoto(label) => self.edit_photo(label),
        }
        .ok()
    }

    pub(in crate::editor) fn commit_control(
        &mut self,
        edit: ProjectEdit,
        response: ui::ControlResponse,
    ) {
        if response.active {
            let slot = if edit.description().1.is_some() {
                &mut self.document.visit.control
            } else {
                &mut self.document.control
            };
            *slot = Some(Gesture {
                id: response.id,
                edit,
                seen: true,
            });
        } else {
            self.accept_control(edit);
        }
    }

    fn accept_control(&mut self, edit: ProjectEdit) {
        if let Err(error) = self.commit_project(edit) {
            self.status.set(format!("Edit rejected: {error}"));
        }
    }

    pub(in crate::editor) fn begin_control_pass(&mut self, interrupted: bool) {
        for slot in [&mut self.document.control, &mut self.document.visit.control] {
            if interrupted {
                *slot = None;
            } else if let Some(gesture) = slot {
                gesture.seen = false;
            }
        }
        self.begin_gamma_pass(interrupted);
    }

    pub(in crate::editor) fn end_control_pass(&mut self, released: bool) {
        // A tab, disclosure or fullscreen transition may hide the owning widget.
        // A release in that very pass still completes the last visible adjustment.
        let unseen = |gesture: &mut Gesture| !gesture.seen;
        let hidden = self
            .document
            .control
            .take_if(unseen)
            .or_else(|| self.document.visit.control.take_if(unseen));
        if released && let Some(gesture) = hidden {
            self.accept_control(gesture.edit);
        }
        self.end_gamma_pass(released);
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
