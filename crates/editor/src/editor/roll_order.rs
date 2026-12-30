use super::editing::{ProjectEdit, session::Writer};
use super::{
    ActivityOptions, Document, SourceId, context::Context, files::Departure, thumbnails, ui, viewer,
};
use crate::Error;
use crate::source::CaptureTime;
use std::sync::Arc;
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

pub(super) fn sort_control(ui: &mut egui::Ui, enabled: bool, size: f32) -> Option<Sort> {
    let button = ui::icons::button_at(
        ui,
        ui::icons::Icon::Sort,
        enabled,
        "Sort photos",
        "Sort photos",
        size,
    );
    ui::command_menu(&button, egui::RectAlign::TOP_START, |ui| {
        ui.label("File name");
        for (sort, label) in [
            (Sort::NameAscending, "A to Z"),
            (Sort::NameDescending, "Z to A"),
        ] {
            if ui.button(label).clicked() {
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
                return Some(sort);
            }
        }
        None
    })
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

pub(super) struct Reordering {
    writer: Writer,
    cache: Arc<crate::source::PixelCache>,
    departure: Departure,
    sort_task: Option<crate::application::Task<()>>,
    pub drag: Option<Drag>,
}

impl Reordering {
    pub fn new(
        writer: Writer,
        cache: Arc<crate::source::PixelCache>,
        departure: Departure,
    ) -> Self {
        Self {
            writer,
            cache,
            departure,
            sort_task: None,
            drag: None,
        }
    }

    pub fn editing(&self) -> bool {
        self.writer.reader().busy()
    }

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
        self.sort_task
            .as_ref()
            .is_some_and(|task| !task.is_finished())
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

impl Reordering {
    fn available(&self, cx: &Context<'_>) -> bool {
        cx.input_available() && !self.editing() && !self.sorting()
    }

    pub fn sort(&mut self, sort: Sort, cx: &Context<'_>) {
        if !self.available(cx) || self.drag.is_some() {
            return;
        }
        let Ok(document) = self.writer.reader().accepted() else {
            return;
        };
        if document.project.sources.len() < 2 {
            return;
        }
        match sort {
            Sort::NameAscending | Sort::NameDescending => {
                let order = by_name(&document.project, sort == Sort::NameDescending);
                self.reorder_now("Sort by file name", &order, cx);
            }
            Sort::CaptureOldest | Sort::CaptureNewest => {
                self.sort_by_capture_time(&document, sort == Sort::CaptureNewest, cx);
            }
        }
    }

    fn sort_by_capture_time(&mut self, document: &Document, newest_first: bool, cx: &Context<'_>) {
        let writer = self.writer.clone();
        let edit = match writer.edit("Sort by capture time") {
            Ok(edit) => edit,
            Err(error) => {
                cx.status(error.to_string());
                return;
            }
        };
        let departure = self.departure.clone();
        let photos: Vec<_> = document
            .project
            .sources
            .iter()
            .map(|source| (source.id, document.photo_facts(source).file.clone()))
            .collect();

        let cache = self.cache.clone();
        let Some(activity) =
            cx.activity(ActivityOptions::new("Reading capture times…").cancellable(
                "Cancel sorting",
                "Cancelling sort…",
                crate::cancellation::Cancellation::default(),
            ))
        else {
            return;
        };
        let task = cx.spawn(async move |cx| {
            let cancel = async {
                activity.cancelled().await;
                Err("Sort cancelled")
            };
            let read = async {
                let progress = activity.reporter();
                let total = photos.len();
                let mut dates = Vec::with_capacity(total);
                progress.progress(0, total);
                for (id, file) in photos {
                    let date = cache.capture_time(file).await.ok().flatten();
                    if !writer.owns(&edit) {
                        return Err("Sort superseded by another edit");
                    }
                    dates.push(PhotoDate { id, date });
                    progress.progress(dates.len(), total);
                }
                Ok(dates)
            };
            let result = futures_lite::future::or(cancel, read).await;
            drop(activity);

            let photos = match result {
                Ok(photos) => photos,
                Err(reason) => return cx.status(reason),
            };
            if departure.leaving() {
                cx.status("Sort not applied; leaving this project");
                return;
            }
            let undated = photos.iter().filter(|photo| photo.date.is_none()).count();
            if undated == photos.len() {
                cx.status("No capture times found; order unchanged");
                return;
            }
            let order = by_date(photos, newest_first);
            match apply_order(&writer, edit, &order) {
                Err(error) => cx.status(error.to_string()),
                Ok(()) if undated == 0 => cx.status("Sorted by capture time"),
                Ok(()) => cx.status(format!(
                    "Sorted by capture time; undated photos at the end ({undated})"
                )),
            }
        });
        if task.is_none() {
            cx.status("Application stopped");
        }
        self.sort_task = task;
    }

    pub fn drop_at(&mut self, slot: usize, cx: &Context<'_>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if !self.available(cx) {
            return;
        }
        let Ok(document) = self.writer.reader().accepted() else {
            return;
        };
        if drag.current(document.project.source_ids())
            && let Some(order) = drag.reordered(slot)
        {
            self.reorder_now("Reorder photos", &order, cx);
        }
    }

    fn reorder_now(&self, label: &'static str, order: &[SourceId], cx: &Context<'_>) {
        if let Err(error) = self
            .writer
            .edit(label)
            .and_then(|edit| apply_order(&self.writer, edit, order))
        {
            cx.status(error.to_string());
        }
    }
}

fn apply_order(writer: &Writer, mut edit: ProjectEdit, order: &[SourceId]) -> Result<(), Error> {
    if edit.initial().source_ids().ne(order.iter().copied()) {
        edit.try_update(|project| project.reorder_photos(order))?;
        writer.commit(edit)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
