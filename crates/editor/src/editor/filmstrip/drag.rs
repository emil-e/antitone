use crate::editor::{SourceId, thumbnails, viewer};
use std::collections::HashSet;

pub(super) struct Drag {
    pub(super) order: Vec<SourceId>,
    pub(super) moved: HashSet<SourceId>,
    name: String,
    camera_preview: Option<thumbnails::CameraPreviewDraw>,
}

impl Drag {
    pub(super) fn new(
        order: Vec<SourceId>,
        lead: SourceId,
        selection: &viewer::Selection,
        name: String,
        camera_preview: Option<thumbnails::CameraPreviewDraw>,
    ) -> Self {
        let moved = if selection.contains(lead) {
            order
                .iter()
                .copied()
                .filter(|id| selection.contains(*id))
                .collect()
        } else {
            HashSet::from([lead])
        };
        Self {
            order,
            moved,
            name,
            camera_preview,
        }
    }

    pub(super) fn contains(&self, id: SourceId) -> bool {
        self.moved.contains(&id)
    }

    pub(super) fn current(&self, order: impl IntoIterator<Item = SourceId>) -> bool {
        self.order.iter().copied().eq(order)
    }

    pub(super) fn position(&self, ui: &egui::Ui, content: egui::Rect, pitch: f32) -> Option<usize> {
        let clip = ui.clip_rect().intersect(content);
        let pointer = ui.input(|input| input.pointer.interact_pos())?;
        if !clip.contains(pointer) {
            return None;
        }
        let slot = (((pointer.x - content.left()) / pitch).round() as usize).min(self.order.len());
        if ui.input(|input| input.pointer.primary_down()) {
            // Scroll toward the pointer at the edges, including a partially shown card.
            let edge = 30.;
            let right = (1. - (clip.right() - pointer.x) / edge).clamp(0., 1.);
            let left = (1. - (pointer.x - clip.left()) / edge).clamp(0., 1.);
            let step = ui.input(|input| input.stable_dt).min(1. / 30.) * 480.;
            if right != left {
                ui.scroll_with_delta(egui::vec2((left - right) * step, 0.));
                ui.ctx().request_repaint();
            }
        }
        Some(slot)
    }

    pub(super) fn paint(&self, ui: &egui::Ui, content: egui::Rect, pitch: f32, slot: usize) {
        let ink = ui.visuals().selection.stroke.color;
        let x = (content.left() + slot as f32 * pitch - 6.).max(content.left() + 1.);
        let painter = ui.painter();
        painter.vline(x, content.y_range(), egui::Stroke::new(2., ink));
        for y in [content.top() + 1., content.bottom() - 1.] {
            painter.hline((x - 4.)..=(x + 4.), y, egui::Stroke::new(2., ink));
        }

        let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) else {
            return;
        };
        let foreground = ui.ctx().layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            ui.id().with("photo-drag"),
        ));
        let label = if self.moved.len() > 1 {
            format!("{} photos", self.moved.len())
        } else {
            self.name.clone()
        };

        let galley = foreground.layout_no_wrap(
            label,
            egui::FontId::proportional(12.),
            ui.visuals().text_color(),
        );
        let preview_size = self
            .camera_preview
            .as_ref()
            .map_or(egui::Vec2::ZERO, |preview| {
                preview.fitted_size(egui::vec2(116., 72.))
            });
        let size = egui::vec2(
            galley.size().x.max(preview_size.x) + 16.,
            galley.size().y + preview_size.y + 12.,
        );
        let x = (pointer.x - size.x / 2.).clamp(
            ui.ctx().content_rect().left(),
            (ui.ctx().content_rect().right() - size.x).max(ui.ctx().content_rect().left()),
        );
        let rect = egui::Rect::from_min_size(egui::pos2(x, content.top() - size.y - 6.), size);
        foreground.rect(
            rect,
            4.,
            ui.visuals().window_fill(),
            egui::Stroke::new(1., ink),
            egui::StrokeKind::Inside,
        );
        if let Some(preview) = &self.camera_preview {
            let image = egui::Rect::from_center_size(
                egui::pos2(rect.center().x, rect.top() + 4. + preview_size.y / 2.),
                preview_size,
            );
            preview.paint(&foreground, image);
        }
        foreground.galley(
            egui::pos2(rect.left() + 8., rect.top() + 6. + preview_size.y),
            galley,
            ui.visuals().text_color(),
        );
    }
}
