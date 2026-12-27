use super::{Editor, ui, workspace_input::WorkspaceBlock};
use std::rc::Rc;

pub(super) trait ApplicationModal {
    fn show(&self, editor: &mut Editor, context: &egui::Context, escape_available: bool) -> bool;
}

pub(super) struct Panel {
    modal: Rc<dyn ApplicationModal>,
    workspace: WorkspaceBlock,
}

impl Panel {
    pub fn is_covered(&self) -> bool {
        self.workspace.is_covered()
    }
}

pub(super) fn closeable(
    context: &egui::Context,
    id: egui::Id,
    escape_available: bool,
    footer_link: Option<ui::ExternalLink>,
    body: impl FnOnce(&mut egui::Ui),
) -> bool {
    let actions = [ui::DialogAction::new((), "Close", ui::DialogRole::Primary)];
    let (_, close) = ui::Dialog::new(&actions)
        .footer_link(footer_link)
        .initial_focus(())
        .escape(escape_available, ())
        .show(context, id, body);
    close.is_some()
}

impl Editor {
    pub(super) fn open_application_panel(&mut self, modal: impl ApplicationModal + 'static) {
        self.panel = Some(Panel {
            modal: Rc::new(modal),
            workspace: self.workspace_input.block(),
        });
    }

    pub(super) fn application_panel(
        &mut self,
        context: &egui::Context,
        escape_available: bool,
    ) -> bool {
        let Some(panel) = &self.panel else {
            return false;
        };
        let escape_available = escape_available && !panel.is_covered();
        // Lend the modal editor access without moving the slot or its reservation.
        let modal = Rc::clone(&panel.modal);
        modal.show(self, context, escape_available)
            && self
                .panel
                .as_ref()
                .is_some_and(|panel| Rc::ptr_eq(&panel.modal, &modal))
    }

    pub(super) fn dismiss_application_panel(&mut self, context: &egui::Context) {
        if self.document.files.allow_close() || self.panel.as_ref().is_none_or(Panel::is_covered) {
            return;
        }
        self.panel = None;
        ui::surrender_keyboard_focus(context);
        context.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Replacing;
    struct Replacement;

    impl ApplicationModal for Replacing {
        fn show(&self, editor: &mut Editor, _: &egui::Context, _: bool) -> bool {
            editor.open_application_panel(Replacement);
            true
        }
    }

    impl ApplicationModal for Replacement {
        fn show(&self, _: &mut Editor, _: &egui::Context, _: bool) -> bool {
            true
        }
    }

    #[test]
    fn a_replaced_panel_cannot_dismiss_its_replacement() {
        let mut editor = Editor::state();
        let context = egui::Context::default();
        editor.open_application_panel(Replacing);

        assert!(!editor.application_panel(&context, true));
        assert!(editor.workspace_input.is_blocked());
        assert!(!editor.panel.as_ref().unwrap().is_covered());

        assert!(editor.application_panel(&context, true));
        editor.dismiss_application_panel(&context);
        assert!(editor.panel.is_none());
        assert!(!editor.workspace_input.is_blocked());
    }
}
