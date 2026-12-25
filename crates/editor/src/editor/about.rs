use super::{
    Editor,
    panels::{self, ApplicationModal},
    ui::{self, ExternalLink},
};

pub(super) struct About;

impl ApplicationModal for About {
    fn show(&self, _editor: &mut Editor, context: &egui::Context, escape_available: bool) -> bool {
        panels::closeable(
            context,
            egui::Id::new("about-panel"),
            escape_available,
            Some(ExternalLink {
                label: "Licenses and notices",
                url: "https://github.com/emil-e/antitone/blob/main/NOTICE.md",
            }),
            contents,
        )
    }
}

fn contents(ui: &mut egui::Ui) {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macOS, Apple Silicon".to_owned(),
        ("windows", "x86_64") => "Windows, x64".to_owned(),
        (os, arch) => format!("{os}, {arch}"),
    };
    let version = format!("Version {}  ·  {platform}", env!("CARGO_PKG_VERSION"));
    let ink = ui.visuals().widgets.inactive.fg_stroke.color;
    ui.horizontal_top(|ui| {
        ui::app_icon(ui, 64.);
        ui.add_space(10.);
        ui.vertical(|ui| {
            ui.add_space(6.);
            ui::wordmark(ui, 26.);
            ui.label(egui::RichText::new(version).size(14.).color(ink));
        });
    });
    ui.add_space(8.);
    ui.label(
        egui::RichText::new("A photo editor for film scans and digital RAW files.")
            .size(15.)
            .strong(),
    );
    ui.separator();
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(0, 7))
        .show(ui, credits);
    ui.separator();
}

fn credits(ui: &mut egui::Ui) {
    egui::Grid::new("about-credits")
        .num_columns(2)
        .spacing(egui::vec2(40., 4.))
        .show(ui, |ui| {
            for (label, url, author) in [
                (
                    "Antitone",
                    "https://github.com/emil-e/antitone",
                    "© Emil Sahlén",
                ),
                (
                    "spektrafilm",
                    "https://github.com/andreavolpato/spektrafilm",
                    "Andrea Volpato",
                ),
                (
                    "Athanor 2027",
                    "https://github.com/alchemy-color/athanor",
                    "Paulo Cunha Martins · Alchemy Color",
                ),
            ] {
                ExternalLink { label, url }.show(ui);
                ui.label(ui::instrument_readout(author, 14.).strong());
                ui.end_row();
            }
        });
}
