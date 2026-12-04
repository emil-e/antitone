//! Recorded per-photo exposure baselines, separate from editable grading controls.
use crate::{
    exposure_reference::ReferenceExposure,
    project::{Project, SourceId},
};
// Part of the disk thumbnail key, not the project format.
pub const CACHE_REVISION: u32 = 1;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub source: SourceId,
    pub reference: ReferenceExposure,
}

/// Captured initialization facts are independent of accepted edits and undo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub entries: Vec<Entry>,
}

impl Metadata {
    pub fn take_from_project(project: &mut Project) -> Self {
        Self {
            entries: project
                .sources
                .iter_mut()
                .filter_map(|source| {
                    Some(Entry {
                        source: source.id,
                        reference: ReferenceExposure::Recorded(source.starting_ev.take()?),
                    })
                })
                .collect(),
        }
    }

    pub fn apply_to_project(&self, project: &mut Project) {
        for entry in &self.entries {
            if let Ok(source) = project.source_mut(entry.source) {
                source.starting_ev = Some(entry.reference.ev());
            }
        }
    }

    pub fn for_project(&self, project: &Project) -> Self {
        Self {
            entries: self
                .entries
                .iter()
                .filter(|entry| project.contains_source(entry.source))
                .cloned()
                .collect(),
        }
    }
}

#[cfg(all(feature = "raw", any(feature = "gpu", test)))]
type Slot = std::sync::Arc<std::sync::OnceLock<ReferenceExposure>>;

/// Document-owned baseline initialization, independent of optional pixel retention.
#[cfg(all(feature = "raw", any(feature = "gpu", test)))]
#[derive(Default)]
pub struct Store {
    values: std::sync::Mutex<Vec<(SourceId, std::path::PathBuf, Slot)>>,
}

#[cfg(all(feature = "raw", any(feature = "gpu", test)))]
impl Store {
    pub fn restored(
        metadata: &Metadata,
        origin: impl Fn(SourceId) -> Option<std::path::PathBuf>,
    ) -> Self {
        let store = Self::default();
        store.restore(metadata, origin);
        store
    }

    pub fn restore(
        &self,
        metadata: &Metadata,
        origin: impl Fn(SourceId) -> Option<std::path::PathBuf>,
    ) {
        for entry in &metadata.entries {
            if let Some(origin) = origin(entry.source) {
                let _ = self
                    .memo(entry.source, &origin)
                    .set(entry.reference.clone());
            }
        }
    }

    // History can reuse a numeric SourceId for a different imported photo. The
    // locator separates those runtime slots; saved values still restore by photo ID.
    pub fn memo(&self, source: SourceId, origin: &std::path::Path) -> Slot {
        let mut values = self.values.lock().unwrap();
        if let Some((_, _, value)) = values
            .iter()
            .find(|(id, path, _)| *id == source && path == origin)
        {
            return value.clone();
        }
        let value = std::sync::Arc::new(std::sync::OnceLock::new());
        values.push((source, origin.to_owned(), value.clone()));
        value
    }

    pub fn get(&self, source: SourceId, origin: &std::path::Path) -> Option<ReferenceExposure> {
        self.values
            .lock()
            .unwrap()
            .iter()
            .find(|(id, path, _)| *id == source && path == origin)
            .and_then(|(_, _, value)| value.get().cloned())
    }

    pub fn snapshot(
        &self,
        project: &Project,
        origin: impl Fn(SourceId) -> Option<std::path::PathBuf>,
    ) -> Metadata {
        Metadata {
            entries: self
                .values
                .lock()
                .unwrap()
                .iter()
                .filter_map(|(id, path, value)| {
                    if origin(*id).as_ref() != Some(path) {
                        return None;
                    }
                    Some(Entry {
                        source: *id,
                        reference: value.get()?.clone(),
                    })
                })
                .filter(|entry| project.source(entry.source).is_ok())
                .collect(),
        }
    }
}
