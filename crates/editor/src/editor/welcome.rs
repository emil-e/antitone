use super::{Editor, UiContext, files::FileAction, ui::Icon};
use std::path::PathBuf;

mod view;

const GETTING_STARTED_GUIDE: &str =
    "https://github.com/emil-e/antitone/blob/main/guide/getting-started.md";

const LAUNCHERS: [(FileAction, Icon, &str, &str); 3] = [
    (
        FileAction::Add,
        Icon::Import,
        "Add Scans…",
        "Start with camera RAW files",
    ),
    (
        FileAction::Open,
        Icon::Folder,
        "Open Project…",
        "Browse for a saved project",
    ),
    (
        FileAction::New,
        Icon::Project,
        "New Empty Project",
        "Open a blank workspace",
    ),
];

enum Choice {
    Dismiss,
    File(FileAction),
    Recent(PathBuf),
    Guide,
}

impl Editor {
    /// Present Welcome on a desktop launch without an incoming document or edit request.
    pub fn show_startup_welcome(&mut self) {
        self.welcome = true;
    }

    pub(super) fn show_welcome(
        &mut self,
        ui: &mut egui::Ui,
        escape_available: bool,
        cx: &UiContext<'_, Self>,
    ) {
        let Some(choice) = view::show(
            ui,
            escape_available,
            self.preferences.recent_projects.entries(),
        ) else {
            return;
        };
        let context = ui.ctx();
        match choice {
            Choice::Dismiss => {
                self.welcome = false;
                super::ui::surrender_keyboard_focus(context);
            }
            Choice::File(command) => self.file_action(command, context, cx),
            Choice::Recent(path) => self.request_open_project(Some(path), context, cx),
            Choice::Guide => context.open_url(egui::OpenUrl::new_tab(GETTING_STARTED_GUIDE)),
        }
        if !self.welcome {
            context.request_repaint();
        }
    }
}
