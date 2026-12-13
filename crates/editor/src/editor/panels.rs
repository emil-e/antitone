use super::{Editor, UiContext, files::FileAction, ui, welcome, workspace_input::WorkspaceBlock};

pub(super) struct Panel {
    pub kind: Kind,
    workspace: WorkspaceBlock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Information(ui::AppPanel),
    Welcome,
}

impl Panel {
    pub fn is_covered(&self) -> bool {
        self.workspace.is_covered()
    }

    pub fn offers_file_command(&self, command: FileAction) -> bool {
        match self.kind {
            Kind::Information(_) => false,
            Kind::Welcome => welcome::offers_file_command(command),
        }
    }
}

pub(super) enum Action {
    Dismiss,
    Welcome(welcome::Action),
}

impl Editor {
    pub(super) fn open_application_panel(&mut self, kind: Kind) {
        self.panel = Some(Panel {
            kind,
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
        match panel.kind {
            Kind::Information(kind) => ui::app_panel(context, kind, escape_available, |ui| {
                self.cache_preferences(ui)
            })
            .then_some(Action::Dismiss),
            Kind::Welcome => welcome::show(
                context,
                escape_available,
                self.preferences.recent_projects.entries(),
            )
            .map(Action::Welcome),
        }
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
            Action::Welcome(action) => self.respond_to_welcome(action, context, cx),
        }
        if self.panel.is_none() {
            ui::surrender_keyboard_focus(context);
        }
        context.request_repaint();
    }
}
