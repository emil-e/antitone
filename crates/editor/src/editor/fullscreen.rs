use super::*;
use egui::{Key, KeyboardShortcut, Modifiers};

pub(super) const TOGGLE_FULLSCREEN: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::NONE, Key::F);
pub(super) const EXIT_FULLSCREEN: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::NONE, Key::Escape);

pub(super) struct Button {
    pub active: bool,
    pub enabled: bool,
}

impl Button {
    pub fn show(self, ui: &mut egui::Ui) -> bool {
        use ui::icons::Icon;
        let toggle = ui.ctx().format_shortcut(&TOGGLE_FULLSCREEN);
        let (icon, name, help) = if self.active {
            let exit = ui.ctx().format_shortcut(&EXIT_FULLSCREEN);
            (
                Icon::ExitFullscreen,
                "Exit fullscreen",
                format!("Exit fullscreen ({toggle} or {exit})."),
            )
        } else {
            (
                Icon::Fullscreen,
                "Fullscreen viewing",
                format!("Enlarge the current viewer ({toggle})."),
            )
        };
        ui::icons::button(ui, icon, self.enabled, name, &help).clicked()
    }
}

pub(super) struct Fullscreen {
    native_before: bool,
    restored: bool,
    exiting: bool,
}

impl Editor {
    pub(super) fn fullscreen_available(&self) -> bool {
        !self.welcome && !self.workspace_input.is_blocked() && !self.document.files.allow_close()
    }

    pub(super) fn toggle_fullscreen(&mut self, context: &egui::Context) {
        if !self.fullscreen_available() {
            return;
        }
        if let Some(view) = &mut self.fullscreen {
            if !view.exiting {
                view.exiting = true;
            }
        } else {
            self.fullscreen = Some(Fullscreen {
                native_before: context.input(|input| input.viewport().fullscreen == Some(true)),
                restored: false,
                exiting: false,
            });
            ui::ViewerBar::reset_overlay(context);
        }
        context.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        context.request_repaint();
    }

    pub(super) fn fullscreen_requested(&self) -> bool {
        self.fullscreen.as_ref().is_some_and(|view| !view.exiting)
    }

    pub(super) fn fullscreen_changed(&mut self, active: bool) {
        if !active && let Some(view) = &mut self.fullscreen {
            view.restored = true;
        }
    }

    pub(super) fn update_fullscreen(&mut self, context: &egui::Context) {
        let native = context.input(|input| input.viewport().fullscreen);
        let Some(view) = &self.fullscreen else {
            return;
        };
        let native_exit = !view.exiting && view.native_before && native == Some(false);
        let returned = view.exiting && view.restored;
        if native_exit || returned {
            // An Escape arriving with the host's return still belongs to fullscreen.
            context.input_mut(|input| input.consume_shortcut(&EXIT_FULLSCREEN));
            self.fullscreen = None;
            context.request_repaint();
        }
    }

    pub(super) fn fullscreen_shortcuts(
        &mut self,
        ui: &egui::Ui,
        text_was_focused: bool,
        popup_was_closed: bool,
    ) {
        if !self.fullscreen_available()
            || !popup_was_closed
            || !self.workspace_input.shortcuts_allowed(ui.ctx())
            || text_was_focused && ui.input(|input| input.key_pressed(EXIT_FULLSCREEN.logical_key))
            || ui.input(|input| input.pointer.any_down() || input.multi_touch().is_some())
        {
            return;
        }
        if ui.input_mut(|input| input.consume_shortcut(&TOGGLE_FULLSCREEN))
            || self.fullscreen.is_some()
                && ui.input_mut(|input| input.consume_shortcut(&EXIT_FULLSCREEN))
        {
            self.toggle_fullscreen(ui.ctx());
            self.update_fullscreen(ui.ctx());
        }
    }
}

#[cfg(test)]
mod tests;
