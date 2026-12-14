use super::{
    Editor,
    panels::{self, Action, ApplicationModal},
};

pub(super) struct About;

impl ApplicationModal for About {
    fn show(
        &self,
        _editor: &mut Editor,
        context: &egui::Context,
        escape_available: bool,
    ) -> Option<Action> {
        panels::closeable(
            context,
            egui::Id::new("about-panel"),
            escape_available,
            |ui| {
                ui.heading("Antitone");
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("An editor for camera-scanned film negatives.");
                ui.label("Analyze a roll, refine your photographs, and export TIFF or EXR.");
                ui.small("Copyright © Emil Sahlén · No warranty");
                ui.hyperlink_to(
                    "Original Antitone code: MIT license",
                    "https://opensource.org/license/MIT",
                );
                ui.hyperlink_to(
                    "spektrafilm by Andrea Volpato",
                    "https://github.com/andreavolpato/spektrafilm",
                );
                ui.small("Profile data: CC BY-SA 4.0 · Native algorithm ports: GPLv3");
                ui.small("Packaged builds include third-party licenses in Resources/Licenses.");
                ui.small("Development build · macOS on Apple Silicon");
            },
        )
    }
}
