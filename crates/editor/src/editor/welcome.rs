use super::{Editor, UiContext, files::FileAction, panels, ui::Icon};
use std::path::PathBuf;

mod view;
pub(super) use view::show;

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

pub(super) enum Action {
    Dismiss,
    File(FileAction),
    Recent(PathBuf),
    Guide,
}

pub(super) fn offers_file_command(command: FileAction) -> bool {
    LAUNCHERS.iter().any(|&(action, ..)| action == command)
}

impl Editor {
    /// Present Welcome on a desktop launch without an incoming document or edit request.
    pub fn show_startup_welcome(&mut self) {
        self.open_application_panel(panels::Kind::Welcome);
    }

    pub(super) fn respond_to_welcome(
        &mut self,
        action: Action,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) {
        match action {
            Action::Dismiss => self.panel = None,
            Action::File(command) => self.file_action(command, cx),
            Action::Recent(path) => self.request_open_project(Some(path), cx),
            Action::Guide => context.open_url(egui::OpenUrl::new_tab(GETTING_STARTED_GUIDE)),
        }
    }
}
