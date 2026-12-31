use crate::{
    Error,
    project::{AdjustmentLayerId, Photo, PhotoId, Project},
    repair::RepairId,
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
    photo: u64,
    photos: HashMap<PhotoId, PhotoIds>,
}

struct PhotoIds {
    layer: u64,
    repair: u64,
}

impl From<&Photo> for PhotoIds {
    fn from(photo: &Photo) -> Self {
        let layer = photo
            .adjustment_layers
            .iter()
            .flat_map(crate::project::AdjustmentLayers::records)
            .map(|record| record.id.0)
            .max()
            .unwrap_or(0);
        let repair = photo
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
            photo: project.photo_ids().map(|id| id.0).max().unwrap_or(0),
            photos: project
                .photos
                .iter()
                .map(|photo| (photo.id, PhotoIds::from(photo)))
                .collect(),
        })))
    }

    pub(super) fn photo(&self, project: &Project) -> Result<PhotoId, Error> {
        let mut counters = self.0.lock().unwrap();
        if counters.photo == 0 {
            counters.photo = project.photo_ids().map(|id| id.0).max().unwrap_or(0);
        }
        next(&mut counters.photo).map(PhotoId)
    }

    pub(super) fn registered(&self, photo: &Photo) {
        self.0
            .lock()
            .unwrap()
            .photos
            .insert(photo.id, PhotoIds::from(photo));
    }

    pub(in crate::editor) fn layer(&self, photo: &Photo) -> Result<AdjustmentLayerId, Error> {
        self.for_photo(photo, |ids| next(&mut ids.layer))
            .map(AdjustmentLayerId)
    }

    pub(in crate::editor) fn repair(&self, photo: &Photo) -> Result<RepairId, Error> {
        self.for_photo(photo, |ids| next(&mut ids.repair))
            .map(RepairId)
    }

    #[cfg(test)]
    pub(in crate::editor) fn next_layer(&self, photo: &Photo) -> u64 {
        self.for_photo(photo, |ids| ids.layer.saturating_add(1))
    }

    fn for_photo<T>(&self, photo: &Photo, f: impl FnOnce(&mut PhotoIds) -> T) -> T {
        let mut counters = self.0.lock().unwrap();
        f(counters
            .photos
            .entry(photo.id)
            .or_insert_with(|| PhotoIds::from(photo)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{editor::document::Document, project::Save};

    fn fixture_photo(path: &str) -> Photo {
        Photo {
            id: PhotoId(0),
            path: path.into(),

            starting_ev: None,
            repairs: Default::default(),
            adjustment_layers: None,
            orientation: Some(Default::default()),
            crop: None,
        }
    }

    #[test]
    fn live_versions_share_ids_but_cold_open_reseeds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("roll.antitone");
        let mut document = Document::default();
        let id = document.register(fixture_photo("one.dng")).unwrap();
        document.save(&path, Save::New).unwrap();
        let mut older = document.clone();
        let photo = document.project.photo(id).unwrap();
        assert_eq!(document.ids.layer(photo).unwrap(), AdjustmentLayerId(1));
        assert_eq!(document.ids.repair(photo).unwrap(), RepairId(1));
        assert_eq!(
            document.register(fixture_photo("two.dng")).unwrap(),
            PhotoId(2)
        );

        let photo = older.project.photo(id).unwrap();
        assert!(photo.adjustment_layers.is_none());
        assert_eq!(older.ids.layer(photo).unwrap(), AdjustmentLayerId(2));
        assert_eq!(older.ids.repair(photo).unwrap(), RepairId(2));
        assert_eq!(
            older.register(fixture_photo("three.dng")).unwrap(),
            PhotoId(3)
        );

        let mut reopened = Document::open(&path).unwrap();
        let photo = reopened.project.photo(id).unwrap();
        assert_eq!(reopened.ids.layer(photo).unwrap(), AdjustmentLayerId(1));
        assert_eq!(reopened.ids.repair(photo).unwrap(), RepairId(1));
        assert_eq!(
            reopened.register(fixture_photo("four.dng")).unwrap(),
            PhotoId(2)
        );
    }

    #[test]
    fn separate_photos_keep_independent_layer_and_repair_ids() {
        let mut document = Document::default();
        let first = document.register(fixture_photo("one.dng")).unwrap();
        let mut copy = document.project.photo(first).unwrap().clone();
        copy.path = "two.dng".into();
        let second = document.register(copy).unwrap();
        for id in [first, second] {
            let photo = document.project.photo(id).unwrap();
            assert_eq!(document.ids.repair(photo).unwrap(), RepairId(1));
            assert_eq!(document.ids.layer(photo).unwrap(), AdjustmentLayerId(1));
        }
    }
}
