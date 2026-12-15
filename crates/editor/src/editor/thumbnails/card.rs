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
        card.caption(ui, name);
        let mut loading = None;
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
                } else {
                    card.loading(ui);
                    loading = Some(ContextualStatus::preview_pending());
                }
                None
            }
        };

        if error.is_some() {
            card.error(ui);
        }
        let mut status = error
            .as_ref()
            .map(|error| ContextualStatus::preview_unavailable("Thumbnail unavailable", error));
        if let Some(reason) = self.warning {
            let warning = ContextualStatus::new(StatusLevel::Warning, reason);
            status = Some(match status {
                Some(status) => status.combine(warning),
                None => warning,
            });
        }
        match (status, loading) {
            (Some(status), Some(loading)) => {
                card.status(ui, &status.combine(loading));
            }
            (Some(status), None) => {
                card.status(ui, &status);
            }
            (None, Some(loading)) => card.describe(&loading),
            (None, None) => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_warned_card_keeps_both_reasons_on_the_photo_action() {
        let context = egui::Context::default();
        context.enable_accesskit();
        let mut output = context.run_ui(Default::default(), |ui| {
            let card = ui::ContactSheetLayout::grid(140.).begin(
                ui,
                ui.min_rect().min,
                ui.id().with("photo"),
                true,
                true,
                Some(egui::Sense::click()),
            );
            Card {
                image: CardImage {
                    thumbnail: None,
                    camera_preview: None,
                },
                warning: Some("No crop proposal".into()),
                outline: None,
            }
            .show(ui, &card, "01.ARW");
        });
        output.textures_delta.clear();
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        let description = nodes
            .iter()
            .find(|(_, node)| node.label() == Some("01.ARW"))
            .and_then(|(_, node)| node.description())
            .unwrap();
        for reason in ["Active photo", "No crop proposal", "Preparing preview."] {
            assert!(description.contains(reason), "{description}");
        }
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Photo warning"))
        );
        assert!(
            !nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Photo updating"))
        );
    }
}
