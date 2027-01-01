use crate::{
    Error, auto_crop as framing,
    crop::Crop,
    editor::{document::Document, viewer::SelectedPhoto},
    project::{PhotoId, Project},
    raw::Rect,
    source_recipe::SourceKey,
    spatial_metadata::Metadata,
};
use std::{
    cell::{OnceCell, RefCell},
    sync::Arc,
};

pub(super) struct Inputs {
    pub(super) document: Arc<Document>,
    pub(super) selected: Option<SelectedPhoto>,
    spatial: Arc<Metadata>,
    spatial_current: OnceCell<bool>,
}

impl Inputs {
    pub(super) fn new(
        document: Arc<Document>,
        spatial: Arc<Metadata>,
        selected: Option<SelectedPhoto>,
    ) -> Self {
        Self {
            document,
            selected,
            spatial,
            spatial_current: OnceCell::new(),
        }
    }

    fn spatial_matches(&self) -> bool {
        *self.spatial_current.get_or_init(|| {
            let inputs = self.document.spatial_inputs();
            self.spatial.matches_inputs(&self.document.project, &inputs)
        })
    }

    pub(super) fn loaded_source_matches(&self, id: PhotoId, key: &SourceKey) -> bool {
        let loaded = self
            .selected
            .as_ref()
            .filter(|photo| photo.id == id)
            .and_then(|photo| photo.loaded.as_ref());
        loaded.is_none_or(|loaded| loaded == key)
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub(super) photo: PhotoId,
    pub(super) proposal: Crop,
    pub(super) draft: Option<Crop>,
    pub(super) key: SourceKey,
    before: Option<Crop>,
}

impl Entry {
    pub(super) fn propose(inputs: &Inputs, id: PhotoId, margin: f64) -> Result<Self, Error> {
        if !inputs.document.project.input.capabilities().auto_crop {
            return Err(Error::UnusableSample("Auto-crop requires a film scan"));
        }
        let photo = inputs.document.project.photo(id)?;
        let key = inputs.document.source_key(id)?;
        if !inputs.loaded_source_matches(id, &key) {
            return Err(Error::UnusableSample(
                "loaded source changed; reopen the photo",
            ));
        }

        let regions = inputs
            .spatial
            .source(id)
            .ok_or(Error::UnusableSample("no prepared picture regions"))?;
        let info = key.info();
        let source = key.inputs().map(|key| key.file().path().to_path_buf());
        if regions.input.area != info.area || source != regions.input.source {
            return Err(Error::UnusableSample(
                "shared picture regions are out of date",
            ));
        }

        let active = info.area.into();
        let proposal = framing::propose_spatial(regions)?;
        let crop = framing::inward_margin(proposal, active, margin)?;
        Ok(Self {
            photo: id,
            proposal,
            before: photo.crop,
            draft: accepted(crop, active),
            key,
        })
    }

    pub(super) fn current(&self, inputs: &Inputs) -> bool {
        let project = &inputs.document.project;
        let Ok(photo) = project.photo(self.photo) else {
            return false;
        };
        inputs
            .document
            .source_key(self.photo)
            .is_ok_and(|key| key == self.key)
            && photo.crop == self.before
            && inputs
                .selected
                .as_ref()
                .is_none_or(|photo| photo.id != self.photo || photo.effective_crop == self.before)
    }

    pub(super) fn crop(&self) -> Crop {
        self.draft
            .unwrap_or_else(|| Crop::from_region(self.key.info().area.into()))
    }

    fn crop_current(&self, inputs: &Inputs) -> bool {
        inputs
            .document
            .project
            .photo(self.photo)
            .is_ok_and(|photo| photo.crop == self.before)
            && inputs
                .selected
                .as_ref()
                .is_none_or(|photo| photo.id != self.photo || photo.effective_crop == self.before)
    }

    pub(super) fn preview_problem(
        &self,
        inputs: &Inputs,
        check_loaded: bool,
    ) -> Option<&'static str> {
        if !self.crop_current(inputs) {
            Some("Crop proposal is out of date")
        } else if check_loaded && !self.loaded_matches(inputs) {
            Some("Loaded photo no longer matches the crop proposal")
        } else {
            None
        }
    }

    fn loaded_matches(&self, inputs: &Inputs) -> bool {
        inputs
            .selected
            .as_ref()
            .filter(|photo| photo.id == self.photo)
            .and_then(|photo| photo.loaded.as_ref())
            .is_none_or(|loaded| loaded == &self.key)
    }
}

#[derive(Clone)]
struct PreviewEvidence {
    project: Arc<Project>,
    path: Option<std::path::PathBuf>,
    current: bool,
}

#[derive(Clone)]
pub(in crate::editor) struct Draft {
    spatial: Arc<Metadata>,
    preview_evidence: RefCell<Option<PreviewEvidence>>,
    #[cfg(test)]
    validations: std::cell::Cell<usize>,
    pub(super) attempted: usize,
    pub(super) summary: String,
    pub(super) entries: Vec<Entry>,
    pub(super) problems: Vec<(PhotoId, String)>,
    pub(super) show_outline: bool,
    pub(super) margin: f64,
}

impl Draft {
    pub(super) fn capture(inputs: &Inputs, photos: Vec<PhotoId>, margin: f64) -> Self {
        let attempted = photos.len();
        let mut entries = Vec::new();
        let mut problems = Vec::new();
        for id in photos {
            match Entry::propose(inputs, id, margin) {
                Ok(entry) => entries.push(entry),
                Err(error) => problems.push((id, format!("No crop proposal: {}", reason(error)))),
            }
        }
        let summary = format!(
            "Auto-crop: {} proposed, {} skipped",
            entries.len(),
            problems.len()
        );
        Self {
            spatial: inputs.spatial.clone(),
            preview_evidence: RefCell::default(),
            #[cfg(test)]
            validations: Default::default(),
            attempted,
            summary,
            entries,
            problems,
            show_outline: true,
            margin,
        }
    }

    #[cfg(test)]
    pub(in crate::editor) fn validation_count(&self) -> usize {
        self.validations.get()
    }

    pub(super) fn belongs_to(&self, inputs: &Inputs) -> bool {
        #[cfg(test)]
        self.validations.set(self.validations.get() + 1);
        inputs.document.project.input.capabilities().auto_crop
            && Arc::ptr_eq(&self.spatial, &inputs.spatial)
            && inputs.spatial_matches()
    }

    /// Reuse source validation across paints of the same accepted evidence. Apply checks live inputs.
    pub(super) fn preview_current(&self, inputs: &Inputs) -> bool {
        if !Arc::ptr_eq(&self.spatial, &inputs.spatial) {
            return false;
        }
        let document = &inputs.document;
        let project = document.project.snapshot();
        let mut memo = self.preview_evidence.borrow_mut();
        if let Some(known) = memo.as_ref()
            && Arc::ptr_eq(&known.project, &project)
            && known.path == document.path
        {
            return known.current;
        }
        let current = self.belongs_to(inputs);
        *memo = Some(PreviewEvidence {
            project,
            path: document.path.clone(),
            current,
        });
        current
    }

    pub(super) fn preview_valid(&self, inputs: &Inputs) -> bool {
        self.preview_current(inputs)
            && !self.entries.is_empty()
            && self.entries.iter().all(|entry| {
                entry.crop_current(inputs)
                    && !self.problems.iter().any(|(id, _)| *id == entry.photo)
            })
    }

    pub(super) fn valid(&self, inputs: &Inputs) -> bool {
        self.belongs_to(inputs)
            && !self.entries.is_empty()
            && self.entries.iter().all(|entry| {
                entry.current(inputs) && !self.problems.iter().any(|(id, _)| *id == entry.photo)
            })
    }

    pub(super) fn candidate(&self, inputs: &Inputs) -> Result<Arc<Project>, Rejection> {
        if !self.valid(inputs) {
            return Err(Rejection::batch(Error::UnusableSample(
                "document, crops or measurements changed",
            )));
        }

        let mut candidate = inputs.document.project.clone();
        for entry in &self.entries {
            let reject = |error| Rejection::photo(entry.photo, error);
            if !inputs.loaded_source_matches(entry.photo, &entry.key) {
                return Err(reject(Error::UnusableSample(
                    "a source changed since the proposal",
                )));
            }
            if let Some(crop) = entry.draft {
                crop.region(entry.key.info().area.into()).map_err(reject)?;
            }
            let photo = candidate.photo_mut(entry.photo).map_err(reject)?;
            photo.crop = entry.draft;
        }
        Ok(candidate.snapshot())
    }

    pub(super) fn problem(
        &self,
        inputs: &Inputs,
        id: PhotoId,
        check_loaded: bool,
    ) -> Option<String> {
        let entry = self.entries.iter().find(|entry| entry.photo == id);
        let problem = self.problems.iter().find(|(photo, _)| *photo == id);
        if (entry.is_some() || problem.is_some()) && !self.preview_current(inputs) {
            return Some("Crop proposals are out of date".into());
        }
        entry
            .and_then(|entry| entry.preview_problem(inputs, check_loaded))
            .map(str::to_owned)
            .or_else(|| problem.map(|(_, reason)| reason.clone()))
    }

    pub(super) fn record_problem(&mut self, photo: PhotoId, reason: String) {
        if let Some((_, old)) = self.problems.iter_mut().find(|(id, _)| *id == photo) {
            *old = reason;
        } else {
            self.problems.push((photo, reason));
        }
    }

    pub(super) fn selected_entry(&self, inputs: &Inputs) -> Option<&Entry> {
        let id = inputs.selected.as_ref()?.id;
        self.entries
            .iter()
            .find(|entry| entry.photo == id)
            .filter(|entry| entry.preview_problem(inputs, true).is_none())
    }
}

#[derive(Debug)]
pub(super) struct Rejection {
    pub(super) photo: Option<PhotoId>,
    pub(super) error: Error,
}

impl Rejection {
    pub(super) fn batch(error: Error) -> Self {
        Self { photo: None, error }
    }

    fn photo(photo: PhotoId, error: Error) -> Self {
        Self {
            photo: Some(photo),
            error,
        }
    }
}

pub(super) fn accepted(crop: Crop, active: Rect) -> Option<Crop> {
    (crop != Crop::from_region(active)).then_some(crop)
}

pub(super) fn reason(error: Error) -> String {
    match error {
        Error::UnusableSample(s) => s.to_owned(),
        error => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{CaptureKey, FileKey};

    #[test]
    fn loaded_photo_matching_checks_nonfirst_inputs_and_their_order() {
        use crate::{capture::CaptureInfo, source_recipe::Inputs as SourceInputs};

        let info = CaptureInfo::synthetic([0, 0, 16, 16], glam::DMat3::IDENTITY.to_cols_array_2d());
        let leaf =
            |path: &str| SourceInputs::Capture(CaptureKey::new(std::path::Path::new(path), &info));
        let key = SourceKey::new(SourceInputs::Rgb(Box::new([
            leaf("red.dng"),
            leaf("green.dng"),
            leaf("blue.dng"),
        ])))
        .unwrap();
        let reordered = SourceKey::new(SourceInputs::Rgb(Box::new([
            leaf("red.dng"),
            leaf("blue.dng"),
            leaf("green.dng"),
        ])))
        .unwrap();
        let replaced = SourceKey::new(SourceInputs::Rgb(Box::new([
            leaf("red.dng"),
            leaf("green.dng"),
            leaf("replacement.dng"),
        ])))
        .unwrap();
        let id = PhotoId(1);
        let inputs = Inputs::new(
            Arc::new(Document::default()),
            Arc::default(),
            Some(SelectedPhoto {
                id,
                orientation: Default::default(),
                effective_crop: None,
                loaded: Some(key.clone()),
            }),
        );
        assert!(inputs.loaded_source_matches(id, &key));
        assert!(!inputs.loaded_source_matches(id, &reordered));
        assert!(!inputs.loaded_source_matches(id, &replaced));
    }

    #[test]
    fn browsing_reuses_the_review_checks_until_supporting_inputs_change() {
        let (mut editor, _directory) = super::super::tests::fixture();
        let document = &mut editor.document;
        let ids: Vec<_> = document.accepted().project.photo_ids().collect();
        let first = Inputs::new(document.accepted(), document.spatial.ready(), None);
        let draft = Draft::capture(&first, ids.clone(), 0.);
        assert!(draft.preview_valid(&first));
        assert!(
            first.spatial_current.get().is_some(),
            "first presentation checks evidence"
        );

        for &id in &ids {
            let visit = Inputs::new(
                document.accepted(),
                document.spatial.ready(),
                Some(SelectedPhoto {
                    id,
                    orientation: Default::default(),
                    effective_crop: None,
                    loaded: None,
                }),
            );
            assert!(draft.preview_valid(&visit));
            assert!(
                visit.spatial_current.get().is_none(),
                "browsing must not capture the roll's spatial inputs again"
            );
        }

        document.fixture().project.photo_mut(ids[1]).unwrap().source =
            crate::project::Source::capture("replaced.ARW".into());
        let changed = Inputs::new(document.accepted(), document.spatial.ready(), None);
        assert!(!draft.preview_valid(&changed));
        assert!(changed.spatial_current.get().is_some());
        assert!(draft.candidate(&changed).is_err());
    }

    #[test]
    fn review_candidate_preserves_order_and_only_crops_captured_targets() {
        let (mut editor, _directory) = super::super::tests::fixture();
        let document = &mut editor.document;
        let mut order = document.accepted().project.photo_ids().collect::<Vec<_>>();
        let (target, peer) = (order[0], order[1]);
        let draft = Draft::capture(
            &Inputs::new(document.accepted(), document.spatial.ready(), None),
            vec![target],
            framing::DEFAULT_MARGIN_PERCENT,
        );

        order.swap(0, 1);
        document.fixture().project.reorder_photos(&order).unwrap();
        let inputs = Inputs::new(document.accepted(), document.spatial.ready(), None);
        let candidate = draft.candidate(&inputs).unwrap();
        assert!(candidate.photo_ids().eq(order));
        assert!(candidate.photo(target).unwrap().crop.is_some());
        assert_eq!(candidate.photo(peer).unwrap().crop, None);
        assert_eq!(
            document.accepted().project.photo(target).unwrap().crop,
            None
        );

        let selected = SelectedPhoto {
            id: target,
            orientation: Default::default(),
            effective_crop: Some(Crop::from_region([200, 150, 100, 90].into())),
            loaded: None,
        };
        let inputs = Inputs::new(
            document.accepted(),
            document.spatial.ready(),
            Some(selected),
        );
        assert!(
            draft.candidate(&inputs).is_err(),
            "a changed effective crop invalidates the proposal"
        );

        let path = std::path::Path::new("foreign.ARW");
        let key = CaptureKey::for_load(
            path,
            FileKey::from_locator(path),
            &document.accepted().known_info(target).unwrap(),
        );
        let selected = SelectedPhoto {
            id: target,
            orientation: Default::default(),
            effective_crop: None,
            loaded: Some(key.into()),
        };
        let inputs = Inputs::new(
            document.accepted(),
            document.spatial.ready(),
            Some(selected),
        );
        assert!(
            draft.valid(&inputs),
            "the captured evidence itself is still current"
        );
        assert_eq!(draft.candidate(&inputs).unwrap_err().photo, Some(target));

        document
            .fixture()
            .project
            .remove_from_filmstrip(peer)
            .unwrap();
        let inputs = Inputs::new(document.accepted(), document.spatial.ready(), None);
        assert!(
            draft.candidate(&inputs).is_err(),
            "even an untargeted photo is part of captured roll membership"
        );
    }
}
