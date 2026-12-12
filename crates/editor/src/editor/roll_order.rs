use super::*;
use crate::{development_metadata::Capture, source::CaptureTime};
use std::{cmp::Ordering, collections::HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    NameAscending,
    NameDescending,
    CaptureOldest,
    CaptureNewest,
}

fn by_name(project: &crate::project::Project, descending: bool) -> Vec<SourceId> {
    let mut names: Vec<_> = project
        .sources
        .iter()
        .map(|source| {
            let name = source.path.file_name().unwrap_or_default();
            (source.id, name.to_string_lossy().to_lowercase())
        })
        .collect();
    names.sort_by(|(_, left), (_, right)| {
        let order = natural_cmp(left.as_bytes(), right.as_bytes());
        if descending { order.reverse() } else { order }
    });
    names.into_iter().map(|(id, _)| id).collect()
}

struct PhotoDate {
    id: SourceId,
    date: Option<CaptureTime>,
    header: Option<Capture>,
}

fn by_date(mut photos: Vec<PhotoDate>, newest_first: bool) -> Vec<SourceId> {
    // Stable sort preserves current order for equal or missing dates.
    photos.sort_by(|left, right| match (left.date, right.date) {
        (Some(left), Some(right)) if newest_first => right.cmp(&left),
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    });
    photos.into_iter().map(|photo| photo.id).collect()
}

pub(super) fn sort_control(ui: &mut egui::Ui, enabled: bool) -> Option<Sort> {
    let button = ui::icons::button(
        ui,
        ui::icons::Icon::Sort,
        enabled,
        "Sort photos",
        "Sort photos",
    );
    egui::Popup::menu(&button)
        .align(egui::RectAlign::TOP_START)
        .show(|ui| {
            ui.label("File name");
            for (sort, label) in [
                (Sort::NameAscending, "A to Z"),
                (Sort::NameDescending, "Z to A"),
            ] {
                if ui.button(label).clicked() {
                    ui.close();
                    return Some(sort);
                }
            }

            ui.separator();
            ui.label("Capture time");
            for (sort, label) in [
                (Sort::CaptureOldest, "Oldest first"),
                (Sort::CaptureNewest, "Newest first"),
            ] {
                if ui.button(label).clicked() {
                    ui.close();
                    return Some(sort);
                }
            }
            None
        })
        .and_then(|response| response.inner)
}

fn natural_cmp(mut left: &[u8], mut right: &[u8]) -> Ordering {
    fn digit_run(text: &[u8]) -> (&[u8], &[u8]) {
        let end = text
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(text.len());
        let first = text[..end]
            .iter()
            .position(|byte| *byte != b'0')
            .unwrap_or(end);
        (&text[first..end], &text[end..])
    }

    while let ([l, l_tail @ ..], [r, r_tail @ ..]) = (left, right) {
        let order = if l.is_ascii_digit() && r.is_ascii_digit() {
            let (l, l_tail) = digit_run(left);
            let (r, r_tail) = digit_run(right);
            (left, right) = (l_tail, r_tail);
            l.len().cmp(&r.len()).then_with(|| l.cmp(r))
        } else {
            (left, right) = (l_tail, r_tail);
            l.cmp(r)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

#[derive(Default)]
pub(super) struct View {
    sort_task: Option<crate::application::Task<()>>,
    pub drag: Option<Drag>,
}

impl View {
    pub fn handle_drag_shortcuts(
        &mut self,
        context: &egui::Context,
        workspace_available: bool,
    ) -> bool {
        if self.drag.is_none() {
            return false;
        }
        if workspace_available
            && context
                .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.cancel_drag(context);
            context.stop_dragging();
        }
        true
    }

    pub fn cancel_drag(&mut self, context: &egui::Context) {
        if self.drag.take().is_some() {
            context.request_repaint();
        }
    }

    pub fn sorting(&self) -> bool {
        self.sort_task.is_some()
    }
}

pub(super) struct Drag {
    order: Vec<SourceId>,
    moved: HashSet<SourceId>,
    name: String,
    camera_preview: Option<thumbnails::CameraPreviewDraw>,
}

impl Drag {
    pub fn new(
        order: Vec<SourceId>,
        lead: SourceId,
        selection: &RollSelection,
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

    pub fn contains(&self, id: SourceId) -> bool {
        self.moved.contains(&id)
    }

    pub fn current(&self, order: impl IntoIterator<Item = SourceId>) -> bool {
        self.order.iter().copied().eq(order)
    }

    /// `slot` lies between cards in the filmstrip order, before removing any moved photo.
    fn reordered(&self, slot: usize) -> Option<Vec<SourceId>> {
        let (before, after) = self.order.split_at(slot);
        let remain = |id: &&SourceId| !self.moved.contains(id);
        let moved = self.order.iter().filter(|id| self.moved.contains(id));
        let next: Vec<_> = before
            .iter()
            .filter(remain)
            .chain(moved)
            .chain(after.iter().filter(remain))
            .copied()
            .collect();
        (next != self.order).then_some(next)
    }

    pub fn position(&self, ui: &egui::Ui, content: egui::Rect, pitch: f32) -> Option<usize> {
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

    pub fn paint(&self, ui: &egui::Ui, content: egui::Rect, pitch: f32, slot: usize) {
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

impl Editor {
    pub(super) fn reorder_available(&self) -> bool {
        !self.editing() && !self.workspace_input.is_blocked() && !self.document.roll_order.sorting()
    }

    pub(super) fn sort_photos(&mut self, sort: Sort, cx: &UiContext<'_, Self>) {
        if !self.reorder_available()
            || self.document.roll_order.drag.is_some()
            || self.document.project.sources.len() < 2
        {
            return;
        }
        match sort {
            Sort::NameAscending | Sort::NameDescending => {
                let order = by_name(&self.document.project, sort == Sort::NameDescending);
                self.apply_photo_order("Sort by file name", &order);
            }
            Sort::CaptureOldest | Sort::CaptureNewest => {
                self.sort_by_capture_time(sort == Sort::CaptureNewest, cx);
            }
        }
    }

    fn sort_by_capture_time(&mut self, newest_first: bool, cx: &UiContext<'_, Self>) {
        let document = &self.document;
        let photos: Vec<_> = document
            .project
            .sources
            .iter()
            .map(|source| {
                let header =
                    document.development_for(source, document.project.input.interpretation());
                let known_date = header.initial_photo().and_then(|_| {
                    let locator = document.state.source_path(source.id).ok()?;
                    document
                        .cache
                        .capture_time(&document.state.file_key(&locator))
                });
                PhotoDate {
                    id: source.id,
                    date: known_date.flatten(),
                    header: known_date.is_none().then_some(header),
                }
            })
            .collect();

        let pending = photos.iter().filter(|photo| photo.header.is_some()).count();
        if pending == 0 {
            self.apply_capture_order(photos, newest_first);
            return;
        }

        let Some(sources) = self.source_provider() else {
            self.status = "Source services unavailable".into();
            return;
        };
        let activity =
            self.activities
                .start(ActivityOptions::new("Reading capture times…").cancellable(
                    "Cancel sorting",
                    "Cancelling sort…",
                    crate::cancellation::Cancellation::default(),
                ));
        let task = cx.spawn(move |cx| async move {
            let before: Vec<_> = photos.iter().map(|photo| photo.id).collect();
            let progress = activity.reporter();
            let photos = futures_lite::future::or(
                async {
                    activity.cancelled().await;
                    None
                },
                async {
                    let mut photos = photos;
                    let mut read = 0;
                    progress.progress(read, pending);
                    for photo in &mut photos {
                        if let Some(header) = &photo.header {
                            photo.date = header
                                .acquire_capture_time(sources.as_ref())
                                .await
                                .ok()
                                .flatten();
                            read += 1;
                            progress.progress(read, pending);
                        }
                    }
                    Some(photos)
                },
            )
            .await;
            drop(activity);

            cx.update(|editor| {
                editor.document.roll_order.sort_task = None;
                match photos {
                    None => editor.status = "Sort cancelled".into(),
                    Some(photos)
                        if editor.reorder_available()
                            && editor.document.project.source_ids().eq(before) =>
                    {
                        editor.apply_capture_order(photos, newest_first)
                    }
                    Some(_) => {
                        editor.status = "Sort not applied; the roll or active edit changed".into()
                    }
                }
            });
        });
        if task.is_none() {
            self.status = "Application stopped".into();
        }
        self.document.roll_order.sort_task = task;
    }

    fn apply_capture_order(&mut self, photos: Vec<PhotoDate>, newest_first: bool) {
        let undated = photos.iter().filter(|photo| photo.date.is_none()).count();
        if undated == photos.len() {
            self.status = "No capture times found; order unchanged".into();
            return;
        }
        let order = by_date(photos, newest_first);
        if self.apply_photo_order("Sort by capture time", &order) {
            self.status = if undated == 0 {
                "Sorted by capture time".into()
            } else {
                format!("Sorted by capture time; undated photos at the end ({undated})")
            };
        }
    }

    pub(super) fn drop_photo_order(&mut self, slot: usize) {
        let Some(drag) = self.document.roll_order.drag.take() else {
            return;
        };
        if !self.reorder_available() || !drag.current(self.document.project.source_ids()) {
            return;
        }
        if let Some(order) = drag.reordered(slot) {
            self.apply_photo_order("Reorder photos", &order);
        }
    }

    fn apply_photo_order(&mut self, label: &'static str, order: &[SourceId]) -> bool {
        if self.document.project.source_ids().eq(order.iter().copied()) {
            return true;
        }

        let result = (|| {
            let mut edit = self.edit_project(label)?;
            edit.update(|project| project.reorder_photos(order))?;
            self.commit_project(edit)
        })();
        if let Err(error) = result {
            self.status = error.to_string();
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests;
