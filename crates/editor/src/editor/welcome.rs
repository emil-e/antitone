use super::{
    Editor,
    files::FileAction,
    panels::{self, ApplicationModal},
    ui::Icon,
};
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

enum Action {
    Dismiss,
    File(FileAction),
    Recent(PathBuf),
    Guide,
}

struct Welcome;

impl ApplicationModal for Welcome {
    fn offers_file_command(&self, command: FileAction) -> bool {
        LAUNCHERS.iter().any(|&(action, ..)| action == command)
    }

    fn show(
        &self,
        editor: &mut Editor,
        context: &egui::Context,
        escape_available: bool,
    ) -> Option<panels::Action> {
        let choice = view::show(
            context,
            escape_available,
            editor.preferences.recent_projects.entries(),
        )?;
        Some(match choice {
            Action::Dismiss => panels::Action::Dismiss,
            Action::File(command) => {
                panels::Action::run(move |editor, _, cx| editor.file_action(command, cx))
            }
            Action::Recent(path) => panels::Action::run(move |editor, _, cx| {
                editor.request_open_project(Some(path), cx)
            }),
            Action::Guide => panels::Action::run(|_, context, _| {
                context.open_url(egui::OpenUrl::new_tab(GETTING_STARTED_GUIDE));
            }),
        })
    }
}

impl Editor {
    /// Present Welcome on a desktop launch without an incoming document or edit request.
    pub fn show_startup_welcome(&mut self) {
        self.open_application_panel(Welcome);
    }
}
