#[cfg(test)]
use super::TextAction;
use egui::{Response, Ui};

const HEADER_HEIGHT: f32 = 32.;

pub(in crate::editor) fn app_header<R>(ui: &mut Ui, actions: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Panel::top("header")
        .exact_size(HEADER_HEIGHT)
        .frame(egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 2)))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                wordmark(ui, 16.);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions)
                    .inner
            })
            .inner
        })
        .inner
}

pub(in crate::editor) fn app_icon(ui: &mut Ui, size: f32) -> Response {
    let texture = embedded_texture(
        ui,
        "Antitone app artwork",
        include_bytes!("../../../../../assets/branding/png/icon-128.png"),
    );
    ui.add(egui::Image::from_texture((
        texture.id(),
        egui::Vec2::splat(size),
    )))
}

pub(in crate::editor) fn wordmark(ui: &mut Ui, height: f32) -> Response {
    let texture = embedded_texture(
        ui,
        "Antitone wordmark",
        include_bytes!("../../../../../assets/branding/wordmark-header.png"),
    );
    let size = texture.size_vec2() * (height / texture.size_vec2().y);
    let response = ui.add(egui::Image::from_texture((texture.id(), size)));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Label, response.enabled(), "Antitone")
    });
    response
}

fn embedded_texture(ui: &Ui, name: &'static str, encoded: &[u8]) -> egui::TextureHandle {
    let id = egui::Id::new(name);
    let cached = ui
        .ctx()
        .data_mut(|data| data.get_temp::<egui::TextureHandle>(id));
    cached.unwrap_or_else(|| {
        let image = image::load_from_memory_with_format(encoded, image::ImageFormat::Png)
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

#[cfg(test)]
mod tests;
