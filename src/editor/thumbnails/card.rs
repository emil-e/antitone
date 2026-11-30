use super::{CardImage, ThumbnailDraw, ui};
use crate::geometry::SourcePoint;

pub(in crate::editor) struct Card<'a> {
    pub image: CardImage<'a>,
    pub warning: Option<String>,
    pub outline: Option<&'a [[f64; 2]; 4]>,
}

impl Card<'_> {
    pub fn show(self, ui: &egui::Ui, card: &ui::ContactSheetCard, name: &str) -> Option<String> {
        use ui::{ContextualStatus, StatusLevel};
        let has_thumbnail = self.image.thumbnail.is_some();
        let error = match self.image.thumbnail {
            Some(Ok(thumbnail)) => {
                draw_thumbnail(thumbnail, self.outline, ui, card.image_rect).err()
            }
            Some(Err(error)) => Some(error),
            None => {
                if let Some(preview) = self.image.camera_preview {
                    let slot = card.image_rect;
                    let rect = egui::Rect::from_center_size(
                        slot.center(),
                        preview.fitted_size(slot.size()),
                    );
                    preview.paint(&ui.painter().with_clip_rect(slot), rect);
                    card.camera_badge(ui);
                } else if self.image.updating {
                    card.loading(ui);
                }
                None
            }
        };

        if error.is_some() {
            card.error(ui);
        }
        card.caption(ui, name);
        let mut status = if let Some(error) = &error {
            Some(ContextualStatus::new(
                StatusLevel::Error,
                format!("Thumbnail unavailable: {error}"),
            ))
        } else if self.image.updating {
            Some(ContextualStatus::new(
                StatusLevel::Activity,
                if has_thumbnail {
                    "Updating preview; showing the previous image."
                } else {
                    "Preparing preview."
                },
            ))
        } else {
            None
        };
        if let Some(reason) = self.warning {
            let warning = ContextualStatus::new(StatusLevel::Warning, reason);
            status = Some(match status {
                Some(status) => status.combine(warning),
                None => warning,
            });
        }
        if let Some(status) = status {
            card.status(ui, &status);
        }
        error
    }
}

fn draw_thumbnail(
    thumbnail: ThumbnailDraw<'_>,
    outline: Option<&[[f64; 2]; 4]>,
    ui: &egui::Ui,
    image_rect: egui::Rect,
) -> Result<(), String> {
    let full = thumbnail.fitted_rect(image_rect);
    let composition = thumbnail.composition;
    let result = thumbnail.show(ui, full);

    if let Some(outline) = outline {
        let [width, height] = composition.size().map(f64::from);
        let points = outline.map(|point| {
            let [x, y] = composition.source_to_frame(SourcePoint(point)).0;
            full.min + egui::vec2((x / width) as f32, (y / height) as f32) * full.size()
        });
        ui.painter()
            .with_clip_rect(full.intersect(ui.clip_rect()))
            .add(egui::Shape::closed_line(
                points.to_vec(),
                ui.visuals().selection.stroke,
            ));
    }
    result
}
