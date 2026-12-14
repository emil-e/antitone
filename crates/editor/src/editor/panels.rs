use super::{Editor, UiContext, files::FileAction, ui, workspace_input::WorkspaceBlock};
use std::rc::Rc;

pub(super) trait ApplicationModal {
    fn show(
        &self,
        editor: &mut Editor,
        context: &egui::Context,
        escape_available: bool,
    ) -> Option<Action>;

    fn offers_file_command(&self, _command: FileAction) -> bool {
        false
    }
}

pub(super) struct Panel {
    modal: Rc<dyn ApplicationModal>,
    workspace: WorkspaceBlock,
}

impl Panel {
    pub fn is_covered(&self) -> bool {
        self.workspace.is_covered()
    }

    pub fn offers_file_command(&self, command: FileAction) -> bool {
        self.modal.offers_file_command(command)
    }
}

type Command = Box<dyn FnOnce(&mut Editor, &egui::Context, &UiContext<'_, Editor>)>;

pub(super) enum Action {
    Dismiss,
    Run(Command),
}

impl Action {
    pub fn run(
        command: impl FnOnce(&mut Editor, &egui::Context, &UiContext<'_, Editor>) + 'static,
    ) -> Self {
        Self::Run(Box::new(command))
    }
}

pub(super) fn closeable(
    context: &egui::Context,
    id: egui::Id,
    escape_available: bool,
    body: impl FnOnce(&mut egui::Ui),
) -> Option<Action> {
    let actions = [ui::DialogAction::new((), "Close", ui::DialogRole::Primary)];
    let (_, close) = ui::Dialog::new(&actions)
        .initial_focus(())
        .escape(escape_available, ())
        .show(context, id, body);
    close.map(|()| Action::Dismiss)
}

impl Editor {
    pub(super) fn open_application_panel(&mut self, modal: impl ApplicationModal + 'static) {
        self.panel = Some(Panel {
            modal: Rc::new(modal),
            workspace: self.workspace_input.block(),
        });
    }

    pub(super) fn take_panel_for_file(&mut self, command: FileAction) -> Option<Panel> {
        if self
            .panel
            .as_ref()
            .is_some_and(|panel| panel.offers_file_command(command))
        {
            self.panel.take()
        } else {
            None
        }
    }

    pub(super) fn application_panel(
        &mut self,
        context: &egui::Context,
        escape_available: bool,
    ) -> Option<Action> {
        let panel = self.panel.as_ref()?;
        let escape_available = escape_available && !panel.is_covered();
        // Lend the modal editor access without moving the slot or its reservation.
        let modal = Rc::clone(&panel.modal);
        let action = modal.show(self, context, escape_available);
        self.panel
            .as_ref()
            .filter(|panel| Rc::ptr_eq(&panel.modal, &modal))
            .and(action)
    }

    pub(super) fn run_panel_action(
        &mut self,
        action: Action,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) {
        let Some(panel) = &self.panel else {
            return;
        };
        if panel.is_covered() || self.allow_close {
            return;
        }
        match action {
            Action::Dismiss => self.panel = None,
            Action::Run(command) => command(self, context, cx),
        }
        if self.panel.is_none() {
            ui::surrender_keyboard_focus(context);
        }
        context.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Replacing;
    struct Replacement;

    impl ApplicationModal for Replacing {
        fn show(&self, editor: &mut Editor, _: &egui::Context, _: bool) -> Option<Action> {
            editor.open_application_panel(Replacement);
            Some(Action::Dismiss)
        }
    }

    impl ApplicationModal for Replacement {
        fn show(&self, _: &mut Editor, _: &egui::Context, _: bool) -> Option<Action> {
            Some(Action::Dismiss)
        }
    }

    #[test]
    fn a_replaced_panel_cannot_dismiss_its_replacement() {
        let mut editor = Editor::state();
        let context = egui::Context::default();
        editor.open_application_panel(Replacing);

        assert!(editor.application_panel(&context, true).is_none());
        assert!(editor.workspace_input.is_blocked());
        assert!(!editor.panel.as_ref().unwrap().is_covered());

        let close = editor.application_panel(&context, true).unwrap();
        editor.run_panel_action(close, &context, &UiContext::render_only());
        assert!(editor.panel.is_none());
        assert!(!editor.workspace_input.is_blocked());
    }
}
