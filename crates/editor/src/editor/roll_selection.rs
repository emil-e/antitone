use super::*;
use egui::{Key, KeyboardShortcut, Modifiers};

pub(super) const TOGGLE_CLICK: Modifiers = Modifiers::COMMAND;
pub(super) const RANGE_CLICK: Modifiers = Modifiers::SHIFT;
pub(super) const SELECT_ACTIVE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::A);

pub(super) enum PhotoCardAction {
    Select(Modifiers),
    Open,
}

impl PhotoCardAction {
    pub fn on_click(response: &egui::Response) -> Option<Self> {
        if !response.clicked() {
            return None;
        }

        response.request_focus();
        let modifiers = response.ctx.input(|input| input.modifiers);
        if modifiers.is_none() && response.double_clicked() {
            Some(Self::Open)
        } else {
            Some(Self::Select(modifiers))
        }
    }
}

pub(super) fn take_navigation_step(context: &egui::Context) -> Option<isize> {
    let step = context.input_mut(|input| {
        let previous = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft);
        let next = input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight);
        if previous {
            Some(-1)
        } else if next {
            Some(1)
        } else {
            None
        }
    });
    if step.is_some() {
        // egui queued spatial focus navigation before these presses were consumed.
        context.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    }
    step
}

use viewer::{Gesture, Navigation};

impl Editor {
    pub(super) fn activate_photo_card(
        &mut self,
        index: usize,
        action: PhotoCardAction,
        cx: &UiContext<'_, Self>,
    ) {
        match action {
            PhotoCardAction::Select(modifiers) => self.select_roll_photo(index, modifiers, cx),
            PhotoCardAction::Open => {
                self.select_roll_photo(index, Modifiers::NONE, cx);
                self.set_view_mode(viewer_ui::Mode::Photo);
            }
        }
    }

    pub(super) fn select_roll_photo(
        &mut self,
        index: usize,
        modifiers: egui::Modifiers,
        cx: &UiContext<'_, Self>,
    ) {
        let gesture = if modifiers.matches_any(RANGE_CLICK) {
            Gesture::Range
        } else if modifiers.matches_logically(TOGGLE_CLICK) {
            Gesture::Toggle
        } else {
            Gesture::Plain
        };
        self.navigate_roll(Navigation::Select(index, gesture), cx);
    }

    pub(super) fn browse_adjacent_roll_photo(&mut self, step: isize, cx: &UiContext<'_, Self>) {
        self.navigate_roll(Navigation::Step(step), cx);
    }

    pub(super) fn select_active_shortcut(&mut self, context: &egui::Context) {
        if context.input_mut(|input| input.consume_shortcut(&SELECT_ACTIVE)) {
            self.select_active_photo_only();
            context.request_repaint();
        }
    }

    pub(super) fn roll_navigation_shortcut(
        &mut self,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) {
        if self.workspace_input.shortcuts_allowed(context)
            && let Some(step) = take_navigation_step(context)
        {
            self.browse_adjacent_roll_photo(step, cx);
        }
    }

    pub(super) fn select_active_photo_only(&mut self) {
        self.document.viewer.select_active_only();
    }

    pub(super) fn request_removal(&mut self, cx: &UiContext<'_, Self>) {
        if self.editing() {
            return;
        }
        let document = self.document.accepted();
        let ids: Vec<_> = document
            .project
            .source_ids()
            .filter(|id| self.document.selection().contains(*id))
            .collect();
        if ids.is_empty() {
            return;
        }
        let title = if ids.len() == 1 {
            "Remove 1 photo from project?".into()
        } else {
            format!("Remove {} photos from project?", ids.len())
        };
        let response = self.dialogs.show(move |context, id, escape| {
            ui::DecisionDialog::new(&title,
                "The photos will be removed from this roll. Their project data will be discarded. Your RAW files are not changed.",
                "Remove photos").destructive().show(context, id, escape)
        });
        self.document.dialog_action = cx.spawn(move |cx| async move {
            if response.await == Ok(ui::DialogChoice::Confirm) {
                cx.update(|editor| editor.remove_selected_photos(ids, &cx));
            }
        });
    }

    fn remove_selected_photos(&mut self, ids: Vec<SourceId>, cx: &UiContext<'_, Self>) {
        let document = self.document.accepted();
        if ids.iter().any(|id| !document.project.contains_source(*id)) {
            self.status
                .set("Photo selection changed; removal cancelled");
            return;
        }
        let mut draft = match self.edit_project("Remove photos") {
            Ok(edit) => edit,
            Err(error) => {
                self.status.set(error.to_string());
                return;
            }
        };
        let index = self.document.active_index().unwrap_or(0);
        let result = draft.update(|project| {
            for id in ids {
                project
                    .remove_from_filmstrip(id)
                    .expect("confirmed ordered source");
            }
        });
        if let Err(error) = result.and_then(|()| self.commit_project(draft)) {
            self.status.set(error.to_string());
            return;
        }
        self.document.retain_source_evidence();
        self.navigate_roll(Navigation::AfterRemoval(index), cx);
    }
}

#[cfg(test)]
mod tests;
