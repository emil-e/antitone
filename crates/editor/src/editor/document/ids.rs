use crate::{
    Error,
    dust_repair::RepairId,
    project::{AdjustmentLayerId, Project, Source, SourceId},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Shared by the document's working copies, not by serialized projects or history entries.
#[derive(Clone, Default)]
pub(in crate::editor) struct Ids(Arc<Mutex<Counters>>);

#[derive(Default)]
struct Counters {
    source: u64,
    photos: HashMap<SourceId, PhotoIds>,
}

struct PhotoIds {
    layer: u64,
    repair: u64,
}

impl From<&Source> for PhotoIds {
    fn from(source: &Source) -> Self {
        let layer = source
            .adjustment_layers
            .iter()
            .flat_map(|stack| &stack.layers)
            .map(|record| record.id.0)
            .max()
            .unwrap_or(0);
        let repair = source
            .repairs
            .repairs()
            .iter()
            .map(|record| record.id.0)
            .max()
            .unwrap_or(0);
        Self { layer, repair }
    }
}

fn next(highest: &mut u64) -> Result<u64, Error> {
    *highest = highest
        .checked_add(1)
        .ok_or(Error::InvalidParameter("document ID space exhausted"))?;
    Ok(*highest)
}

impl Ids {
    pub(super) fn opened(project: &Project) -> Self {
        Self(Arc::new(Mutex::new(Counters {
            source: project.source_ids().map(|id| id.0).max().unwrap_or(0),
            photos: project
                .sources
                .iter()
                .map(|source| (source.id, PhotoIds::from(source)))
                .collect(),
        })))
    }

    pub(super) fn source(&self, project: &Project) -> Result<SourceId, Error> {
        let mut counters = self.0.lock().unwrap();
        if counters.source == 0 {
            counters.source = project.source_ids().map(|id| id.0).max().unwrap_or(0);
        }
        next(&mut counters.source).map(SourceId)
    }

    pub(super) fn registered(&self, source: &Source) {
        self.0
            .lock()
            .unwrap()
            .photos
            .insert(source.id, PhotoIds::from(source));
    }

    pub(in crate::editor) fn layer(&self, source: &Source) -> Result<AdjustmentLayerId, Error> {
        self.for_photo(source, |ids| next(&mut ids.layer))
            .map(AdjustmentLayerId)
    }

    pub(in crate::editor) fn repair(&self, source: &Source) -> Result<RepairId, Error> {
        self.for_photo(source, |ids| next(&mut ids.repair))
            .map(RepairId)
    }

    #[cfg(test)]
    pub(in crate::editor) fn next_layer(&self, source: &Source) -> u64 {
        self.for_photo(source, |ids| ids.layer.saturating_add(1))
    }

    fn for_photo<T>(&self, source: &Source, f: impl FnOnce(&mut PhotoIds) -> T) -> T {
        let mut counters = self.0.lock().unwrap();
        f(counters
            .photos
            .entry(source.id)
            .or_insert_with(|| PhotoIds::from(source)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        editor::document::Document,
        project::{DevelopmentWhiteBalance, Save},
    };

    fn photo(path: &str) -> Source {
        Source {
            id: SourceId(0),
            path: path.into(),
            capture_time: None,

            white_balance: Some(crate::project::RecordedWhiteBalance {
                mode: DevelopmentWhiteBalance::Unity,
                gains: [1.; 4],
            }),
            starting_ev: None,
            repairs: Default::default(),
            adjustment_layers: None,
            orientation: Default::default(),
            crop: None,
        }
    }

    #[test]
    fn live_versions_share_ids_but_cold_open_reseeds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("roll.antitone");
        let mut document = Document::default();
        let id = document.register(photo("one.dng")).unwrap();
        document.save(&path, Save::New).unwrap();
        let mut older = document.clone();
        let source = document.project.source(id).unwrap();
        assert_eq!(document.ids.layer(source).unwrap(), AdjustmentLayerId(1));
        assert_eq!(document.ids.repair(source).unwrap(), RepairId(1));
        assert_eq!(document.register(photo("two.dng")).unwrap(), SourceId(2));

        let source = older.project.source(id).unwrap();
        assert!(source.adjustment_layers.is_none());
        assert_eq!(older.ids.layer(source).unwrap(), AdjustmentLayerId(2));
        assert_eq!(older.ids.repair(source).unwrap(), RepairId(2));
        assert_eq!(older.register(photo("three.dng")).unwrap(), SourceId(3));

        let mut reopened = Document::open(&path).unwrap();
        let source = reopened.project.source(id).unwrap();
        assert_eq!(reopened.ids.layer(source).unwrap(), AdjustmentLayerId(1));
        assert_eq!(reopened.ids.repair(source).unwrap(), RepairId(1));
        assert_eq!(reopened.register(photo("four.dng")).unwrap(), SourceId(2));
    }

    #[test]
    fn separate_photos_keep_independent_layer_and_repair_ids() {
        let mut document = Document::default();
        let first = document.register(photo("one.dng")).unwrap();
        let mut copy = document.project.source(first).unwrap().clone();
        copy.path = "two.dng".into();
        let second = document.register(copy).unwrap();
        for id in [first, second] {
            let source = document.project.source(id).unwrap();
            assert_eq!(document.ids.repair(source).unwrap(), RepairId(1));
            assert_eq!(document.ids.layer(source).unwrap(), AdjustmentLayerId(1));
        }
    }
}
