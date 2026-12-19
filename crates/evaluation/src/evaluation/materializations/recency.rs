//! Promote selected storage, not candidates discovered while planning.
use super::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

impl Entries {
    // Age advances with the cheapest displaced work per byte. A once-expensive
    // image eventually loses to current work unless someone actually uses it.
    pub(super) fn evict_for(
        &mut self,
        retention: &cache::Allowance,
        bytes: u64,
    ) -> Option<cache::Lease> {
        let mut available = retention.limit().saturating_sub(retention.bytes());
        let candidates = self.ordered().filter_map(|(id, entry)| {
            // Unsubmitted recordings reserve their storage until submission or
            // abandonment. Only an explicit limit reduction can revoke it.
            let lease = entry.lease.as_ref()?;
            if bytes != 0 && entry.retained.is_none() {
                return None;
            }
            available = available.saturating_add(lease.bytes());
            Some(Reverse((entry.priority.unwrap_or_default(), id)))
        });
        let candidates = candidates.collect::<Vec<_>>();
        if available < bytes {
            return None;
        }
        let mut victims = BinaryHeap::from(candidates);
        while let Some(Reverse((priority, id))) = victims.pop() {
            self.age = self.age.max(priority);
            let entry = self.get_mut(id).unwrap();
            entry.retained = None;
            entry.lease = None;
            if let Some(lease) = retention.acquire(bytes) {
                return Some(lease);
            }
        }
        None
    }
}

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
