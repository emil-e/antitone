use super::editing::{ProjectEdit, session::Writer};
use super::{ActivityOptions, Document, PhotoId, context::Context, files::Departure};
use crate::Error;
use crate::capture::CaptureTime;
use std::sync::Arc;
use std::{cmp::Ordering, collections::HashSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    NameAscending,
    NameDescending,
    CaptureOldest,
    CaptureNewest,
}

fn by_name(project: &crate::project::Project, descending: bool) -> Vec<PhotoId> {
    let mut names: Vec<_> = project
        .photos
        .iter()
        .map(|photo| {
            let name = photo.source.file_name().unwrap_or_default();
            (photo.id, name.to_string_lossy().to_lowercase())
        })
        .collect();
    names.sort_by(|(_, left), (_, right)| {
        let order = natural_cmp(left.as_bytes(), right.as_bytes());
        if descending { order.reverse() } else { order }
    });
    names.into_iter().map(|(id, _)| id).collect()
}

struct PhotoDate {
    id: PhotoId,
    date: Option<CaptureTime>,
}

fn by_date(mut photos: Vec<PhotoDate>, newest_first: bool) -> Vec<PhotoId> {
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

pub(super) struct RollOrder {
    writer: Writer,
    cache: Arc<crate::capture::PixelCache>,
    departure: Departure,
    sort_task: Option<crate::application::Task<()>>,
}

impl RollOrder {
    pub fn new(
        writer: Writer,
        cache: Arc<crate::capture::PixelCache>,
        departure: Departure,
    ) -> Self {
        Self {
            writer,
            cache,
            departure,
            sort_task: None,
        }
    }

    pub fn sorting(&self) -> bool {
        self.sort_task
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }

    fn editable_roll(&self, cx: &Context<'_>) -> Option<Arc<Document>> {
        let reader = self.writer.reader();
        if !cx.input_available() || reader.busy() || self.sorting() {
            return None;
        }
        let document = reader.accepted().ok()?;
        (document.project.photos.len() > 1).then_some(document)
    }

    pub fn available(&self, cx: &Context<'_>) -> bool {
        self.editable_roll(cx).is_some()
    }

    pub fn sort(&mut self, sort: Sort, cx: &Context<'_>) {
        let Some(document) = self.editable_roll(cx) else {
            return;
        };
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
            .photos
            .iter()
            .map(|photo| {
                (
                    photo.id,
                    document.photo_facts(photo).files().first().clone(),
                )
            })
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

    /// The slot is relative to the original order, before removing the moved photos.
    pub fn move_photos(
        &self,
        original: &[PhotoId],
        moved: &HashSet<PhotoId>,
        slot: usize,
        cx: &Context<'_>,
    ) {
        let Some(document) = self.editable_roll(cx) else {
            return;
        };
        if !document.project.photo_ids().eq(original.iter().copied()) {
            return;
        }

        let (before, after) = original.split_at(slot);
        let remain = |id: &&PhotoId| !moved.contains(id);
        let block = original.iter().filter(|id| moved.contains(id));
        let next: Vec<_> = before
            .iter()
            .filter(remain)
            .chain(block)
            .chain(after.iter().filter(remain))
            .copied()
            .collect();
        if next != original {
            self.reorder_now("Reorder photos", &next, cx);
        }
    }

    fn reorder_now(&self, label: &'static str, order: &[PhotoId], cx: &Context<'_>) {
        if let Err(error) = self
            .writer
            .edit(label)
            .and_then(|edit| apply_order(&self.writer, edit, order))
        {
            cx.status(error.to_string());
        }
    }
}

fn apply_order(writer: &Writer, mut edit: ProjectEdit, order: &[PhotoId]) -> Result<(), Error> {
    if edit.initial().photo_ids().ne(order.iter().copied()) {
        edit.try_update(|project| project.reorder_photos(order))?;
        writer.commit(edit)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
