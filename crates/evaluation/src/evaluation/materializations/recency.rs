//! Promote selected storage, not candidates discovered while planning.
use super::*;
use std::collections::HashSet;

impl Materializations {
    pub(in crate::evaluation) fn used(&self, image: &Arc<ImageValue>) {
        self.used_many(std::iter::once(image));
    }

    pub(in crate::evaluation) fn used_many<'a>(
        &self,
        images: impl IntoIterator<Item = &'a Arc<ImageValue>>,
    ) {
        self.use_values(images, false);
    }

    pub(in crate::evaluation) fn submitted_values<'a>(
        &self,
        images: impl IntoIterator<Item = &'a Arc<ImageValue>>,
    ) {
        self.use_values(images, true);
    }

    fn use_values<'a>(
        &self,
        images: impl IntoIterator<Item = &'a Arc<ImageValue>>,
        submitted: bool,
    ) {
        let images: HashSet<_> = images.into_iter().map(Arc::as_ptr).collect();
        if images.is_empty() {
            return;
        }
        let mut entries = self.0.entries.lock().unwrap();
        let mut used = Vec::new();
        for (id, entry) in entries.ordered() {
            let matches = match &entry.value {
                EntryState::Complete(value) => images.contains(&value.as_ptr()),
                _ => false,
            };
            if matches {
                used.push(id);
            }
        }
        let used: Vec<_> = used
            .into_iter()
            .map(|id| entries.remove(id).unwrap())
            .collect();
        for entry in used {
            if submitted
                && entry.retain
                && entry.lease.is_none()
                && let Some(image) = entry.value.image()
                && let Some(bytes) = image.bytes()
            {
                self.completed(&mut entries, entry, &image, bytes);
            } else {
                entries.push_back(entry);
            }
        }
    }
}
