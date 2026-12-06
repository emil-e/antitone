use super::{Collision, Draft, Kind, Scope};
use crate::{
    editor::{output::filename, ui},
    export::{FloatPrecision, JpegQuality, RenderTarget},
    rendering::OutputTarget,
};
use std::path::Path;

pub(super) fn show(ui: &mut egui::Ui, draft: &mut Draft, selected: usize, all: usize) -> bool {
    ui.heading("Export photos");
    photos(ui, draft, selected, all);
    let choose_folder = destination(ui, &draft.folder);
    output(ui, draft);
    files(ui, draft);

    if let Some(error) = &draft.error {
        ui.label(error);
    }
    choose_folder
}

fn photos(ui: &mut egui::Ui, draft: &mut Draft, selected: usize, all: usize) {
    ui.add_space(8.);
    ui.strong("Photos");
    ui.horizontal_wrapped(|ui| {
        for (scope, label) in [
            (Scope::Selected, format!("Selected photos ({selected})")),
            (Scope::All, format!("All photos ({all})")),
        ] {
            if ui
                .selectable_value(&mut draft.scope, scope, label)
                .changed()
            {
                draft.error = None;
            }
        }
    });
}

fn destination(ui: &mut egui::Ui, folder: &Path) -> bool {
    ui.add_space(8.);
    ui.strong("Destination");
    ui.horizontal(|ui| {
        let choose = ui::TextAction::new("Choose…");
        let available =
            (ui.available_width() - choose.width(ui) - ui.spacing().item_spacing.x).max(1.);
        let size = egui::vec2(available, ui::CONTROL_HEIGHT);
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(size);
                ui.add(
                    egui::Label::new(if folder.as_os_str().is_empty() {
                        "Choose a folder".into()
                    } else {
                        folder.display().to_string()
                    })
                    .truncate(),
                )
                .on_hover_text(folder.display().to_string());
            },
        );
        choose.show(ui).clicked()
    })
    .inner
}

pub(super) fn choose_destination(draft: &mut Draft) {
    let mut picker = rfd::FileDialog::new().set_title("Export destination");
    if !draft.folder.as_os_str().is_empty() {
        picker = picker.set_directory(&draft.folder);
    }
    if let Some(folder) = crate::platform::menu::with_native_dialog(|| picker.pick_folder()) {
        draft.folder = folder;
        draft.error = None;
    }
}

fn output(ui: &mut egui::Ui, draft: &mut Draft) {
    ui.add_space(8.);
    ui.strong("Output");
    format(ui, draft);
    target(ui, draft);
    match draft.kind {
        Kind::Exr => precision(ui, draft),
        Kind::Jpeg => jpeg_quality(ui, draft),
        Kind::Tiff => {
            ui::labelled_row(ui, "Bit depth", None, |ui, _| {
                ui.label("16-bit RGB");
            });
            ui::labelled_row(ui, "Compression", None, |ui, _| {
                ui.label("Lossless · Deflate");
            });
        }
    }
}

fn format(ui: &mut egui::Ui, draft: &mut Draft) {
    ui::labelled_row(ui, "Format", None, |ui, label| {
        egui::ComboBox::from_id_salt("export-format")
            .width(ui.available_width().min(240.))
            .truncate()
            .selected_text(match draft.kind {
                Kind::Tiff => "TIFF",
                Kind::Jpeg => "JPEG",
                Kind::Exr => "EXR",
            })
            .show_ui(ui, |ui| {
                for (kind, label) in [
                    (Kind::Tiff, "TIFF"),
                    (Kind::Jpeg, "JPEG"),
                    (Kind::Exr, "EXR"),
                ] {
                    if ui.selectable_value(&mut draft.kind, kind, label).changed() {
                        draft.error = None;
                    }
                }
            })
            .response
            .labelled_by(label);
    });
}

fn target(ui: &mut egui::Ui, draft: &mut Draft) {
    ui::labelled_row(ui, "Target", None, |ui, label| {
        let current = match draft.render_target() {
            RenderTarget::Display(target) => Some(target),
            RenderTarget::SceneLinearAp0 => None,
        };
        ui.add_enabled_ui(current.is_some(), |ui| {
            egui::ComboBox::from_id_salt("export-target")
                .width(ui.available_width().min(240.))
                .truncate()
                .selected_text(current.map_or_else(|| "Scene-linear AP0".into(), target_label))
                .show_ui(ui, |ui| {
                    let Some(current) = current else { return };
                    let mut choice = current;
                    let format = draft.file_format();
                    for target in OutputTarget::ALL
                        .into_iter()
                        .filter(|&target| format.supports_target(RenderTarget::Display(target)))
                    {
                        ui.selectable_value(&mut choice, target, target_label(target));
                    }
                    if choice != current {
                        draft.target = choice;
                        draft.error = None;
                    }
                })
                .response
                .labelled_by(label);
        });
    });
}

fn target_label(target: OutputTarget) -> String {
    match target {
        OutputTarget::Srgb => "sRGB".into(),
        OutputTarget::DisplayP3 => "Display P3".into(),
        _ => format!("Rec.2020 PQ · {} nit", target.peak_nits()),
    }
}

fn precision(ui: &mut egui::Ui, draft: &mut Draft) {
    ui::labelled_row(ui, "Precision", None, |ui, label| {
        egui::ComboBox::from_id_salt("export-precision")
            .width(ui.available_width().min(240.))
            .truncate()
            .selected_text(match draft.precision {
                FloatPrecision::Half => "Half float · 16-bit",
                FloatPrecision::Full => "Full float · 32-bit",
            })
            .show_ui(ui, |ui| {
                for (precision, label) in [
                    (FloatPrecision::Half, "Half float · 16-bit"),
                    (FloatPrecision::Full, "Full float · 32-bit"),
                ] {
                    if ui
                        .selectable_value(&mut draft.precision, precision, label)
                        .changed()
                    {
                        draft.error = None;
                    }
                }
            })
            .response
            .labelled_by(label);
    });
    ui.small("Creative look and display rendering are not applied.");
}

fn jpeg_quality(ui: &mut egui::Ui, draft: &mut Draft) {
    ui::labelled_row(ui, "Quality", None, |ui, label| {
        let mut value = draft.jpeg_quality.get();
        let response = ui
            .add(egui::Slider::new(&mut value, JpegQuality::RANGE))
            .labelled_by(label);
        if response.changed() {
            draft.jpeg_quality = JpegQuality::new(value).expect("slider constrains JPEG quality");
            draft.error = None;
        }
    });
}

fn files(ui: &mut egui::Ui, draft: &mut Draft) {
    ui.add_space(8.);
    ui.strong("Files");
    ui::labelled_row(ui, "Filename", None, |ui, _| {
        ui.label("Original filename");
    });
    ui::labelled_row(ui, "Suffix", None, |ui, label| {
        let response = ui
            .add(egui::TextEdit::singleline(&mut draft.suffix).desired_width(240.))
            .labelled_by(label);
        if response.changed() {
            draft.error = None;
        }
    });
    if let Ok(name) = filename(
        Path::new("DSC01234.RAW"),
        &draft.suffix,
        draft.file_format(),
    ) {
        ui.small(format!("Example: {}", name.display()));
    }
    ui::labelled_row(ui, "Existing files", None, |ui, label| {
        egui::ComboBox::from_id_salt("export-existing")
            .width(ui.available_width().min(240.))
            .truncate()
            .selected_text(match draft.collision {
                Collision::KeepBoth => "Keep both",
                Collision::Skip => "Skip",
                Collision::Replace => "Replace…",
                #[cfg(test)]
                Collision::Refuse => "Refuse",
            })
            .show_ui(ui, |ui| {
                for (collision, label) in [
                    (Collision::KeepBoth, "Keep both"),
                    (Collision::Skip, "Skip"),
                    (Collision::Replace, "Replace…"),
                ] {
                    if ui
                        .selectable_value(&mut draft.collision, collision, label)
                        .changed()
                    {
                        draft.error = None;
                    }
                }
            })
            .response
            .labelled_by(label);
    });
}
