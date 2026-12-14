use super::{
    Editor,
    panels::{self, Action, ApplicationModal},
};

pub(super) struct Help;

impl ApplicationModal for Help {
    fn show(
        &self,
        _editor: &mut Editor,
        context: &egui::Context,
        escape_available: bool,
    ) -> Option<Action> {
        panels::closeable(
            context,
            egui::Id::new("help-panel"),
            escape_available,
            |ui| {
                ui.heading("Antitone Help");
                help_contents(ui);
            },
        )
    }
}

fn help_contents(ui: &mut egui::Ui) {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    ui.strong("Start a roll");
    ui.label("Choose File → Add Scans… to add camera RAW files. Originals stay in place and are never modified.");
    ui.strong("Develop your photographs");
    ui.label("Use Roll to set calibration and scan orientation. Analyze proposes sampling areas for review before applying a starting grade. Use Photo for individual grading, cropping and cleanup; Rendering chooses the preview and TIFF colour space.");
    ui.strong("Save and export");
    ui.label("Save stores your settings and source references in an .antitone project. Keep the original scans available. File → Export writes selected photos or the whole roll as TIFF or EXR; finish any active draft first.");
    ui.label(
        "Dust repairs are saved in the project and included in exports and filmstrip thumbnails.",
    );
    ui.strong("Inspect the image");
    ui.label("Use the viewer controls to fit, zoom and compare the developed source. F enlarges the same viewer with tools still active; F or Escape returns without discarding drafts. This covers the current display without opening a macOS fullscreen Space.");
    ui.label("Double-click or Option-click a control’s name to reset that value; the reset in a section heading clears the whole group. Hold Shift while dragging a slider or its value, or with the arrow keys, for finer steps.");
    ui.label("Hover an unfamiliar icon for its name and shortcut. Tool-specific gestures are available from the viewer’s help control.");
}
