#[cfg(test)]
use super::TextAction;
use super::dialogs::{Dialog, DialogAction, DialogRole};
use egui::{Response, Ui};

const HEADER_HEIGHT: f32 = 32.;

pub(in crate::editor) fn app_header<R>(ui: &mut Ui, actions: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Panel::top("header")
        .exact_size(HEADER_HEIGHT)
        .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 2)))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                wordmark(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions)
                    .inner
            })
            .inner
        })
        .inner
}

fn wordmark(ui: &mut Ui) -> Response {
    let texture = embedded_texture(
        ui,
        "Antitone wordmark",
        include_bytes!("../../../../../assets/branding/wordmark-header.png"),
        image::ImageFormat::Png,
    );
    // The outlined 16-point inscription is rasterized at 4×, independent of UI fonts.
    let size = texture.size_vec2() / 4.;
    let response = ui.add(egui::Image::from_texture((texture.id(), size)));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, response.enabled(), "Antitone")
    });
    response
}

pub(in crate::editor) fn embedded_texture(
    ui: &Ui,
    name: &'static str,
    encoded: &[u8],
    format: image::ImageFormat,
) -> egui::TextureHandle {
    let id = egui::Id::new(name);
    let cached = ui
        .ctx()
        .data_mut(|data| data.get_temp::<egui::TextureHandle>(id));
    cached.unwrap_or_else(|| {
        let image = image::load_from_memory_with_format(encoded, format)
            .unwrap_or_else(|error| panic!("Invalid embedded artwork {name:?}: {error}"))
            .into_rgba8();
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        let texture = ui
            .ctx()
            .load_texture(name, image, egui::TextureOptions::LINEAR);
        ui.ctx()
            .data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppPanel {
    Settings,
    About,
    Help,
}

pub fn app_panel(
    context: &egui::Context,
    panel: AppPanel,
    escape_available: bool,
    settings: impl FnOnce(&mut egui::Ui),
) -> bool {
    let actions = [DialogAction::new((), "Close", DialogRole::Primary)];
    let (_, close) = Dialog::new(&actions)
        .initial_focus(())
        .escape(escape_available, ())
        .show(
            context,
            egui::Id::new(("application-panel", panel)),
            |ui| match panel {
                AppPanel::Settings => {
                    ui.heading("Settings");
                    ui.strong("Memory");
                    ui.label(
                        "These limits control optional cached data, not total application memory.",
                    );
                    settings(ui);
                }
                AppPanel::About => {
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
                }
                AppPanel::Help => {
                    ui.heading("Antitone Help");
                    help_contents(ui);
                }
            },
        );
    close.is_some()
}

#[cfg(test)]
mod tests;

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
