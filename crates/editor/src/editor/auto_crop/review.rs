use crate::{
    Error, auto_crop as framing,
    crop::Crop,
    editor::document_scope::DocumentScope,
    project::{Project, SourceId},
    raw::Rect,
    source::Development,
    source::FileKey,
    spatial_metadata::{Input, Metadata},
};
use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub(super) struct LoadedPhoto<'a> {
    pub(super) file: &'a FileKey,
    pub(super) development: &'a Development,
    pub(super) area: Rect,
}

pub(super) struct SelectedPhoto<'a> {
    pub(super) id: SourceId,
    pub(super) effective_crop: Option<Crop>,
    pub(super) loaded: Option<LoadedPhoto<'a>>,
}

pub(super) struct Inputs<'a> {
    pub(super) document: &'a DocumentScope,
    pub(super) selected: Option<SelectedPhoto<'a>>,
    spatial: Arc<Metadata>,
    spatial_inputs: OnceCell<HashMap<SourceId, Input>>,
}

impl<'a> Inputs<'a> {
    pub(super) fn new(document: &'a DocumentScope, selected: Option<SelectedPhoto<'a>>) -> Self {
        Self {
            document,
            selected,
            spatial: document.spatial.ready(),
            spatial_inputs: OnceCell::new(),
        }
    }

    fn spatial_matches(&self, metadata: &Metadata) -> bool {
        let inputs = self.spatial_inputs.get_or_init(|| {
            self.document
                .state
                .spatial_inputs_with(&self.document.initialization)
                .into_iter()
                .map(|input| (input.source, input))
                .collect()
        });
        // The store validates geometry on publication. Only its live source bindings can change.
        metadata
            .groups
            .iter()
            .flat_map(|group| &group.sources)
            .all(|row| inputs.get(&row.input.source) == Some(&row.input))
    }

    pub(super) fn loaded_source_matches(&self, id: SourceId, file: &FileKey) -> bool {
        let loaded = self
            .selected
            .as_ref()
            .filter(|photo| photo.id == id)
            .and_then(|photo| photo.loaded.as_ref());
        loaded.is_none_or(|loaded| {
            self.document
                .source_input(id)
                .and_then(|input| input.known_development().cloned())
                .is_ok_and(|development| {
                    loaded.development == &development
                        && loaded.area == Rect::from(development.layout.active_area)
                        && loaded.file == file
                })
        })
    }

    fn file(&self, id: SourceId) -> Result<FileKey, Error> {
        let path = self.document.source_path(id)?;
        Ok(self.document.file_key(&path))
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub(super) source: SourceId,
    pub(super) proposal: Crop,
    pub(super) draft: Option<Crop>,
    pub(super) file: FileKey,
    pub(super) development: Development,
    before: Option<Crop>,
}

impl Entry {
    pub(super) fn propose(inputs: &Inputs<'_>, id: SourceId, margin: f64) -> Result<Self, Error> {
        let source = inputs.document.project.source(id)?;
        let file = inputs.file(id)?;
        if !inputs.loaded_source_matches(id, &file) {
            return Err(Error::UnusableSample(
                "loaded source changed; reopen the photo",
            ));
        }

        let regions = inputs
            .spatial
            .groups
            .iter()
            .flat_map(|group| &group.sources)
            .find(|row| row.input.source == id)
            .ok_or(Error::UnusableSample("no prepared picture regions"))?;
        let development = inputs
            .document
            .source_input(id)?
            .known_development()?
            .clone();
        if regions.input.development != development || file.path() != regions.input.source_path {
            return Err(Error::UnusableSample(
                "shared picture regions are out of date",
            ));
        }

        let active = development.layout.active_area.into();
        let proposal = framing::propose_spatial(regions)?;
        let crop = framing::inward_margin(proposal, active, margin)?;
        Ok(Self {
            source: id,
            proposal,
            before: source.crop,
            draft: accepted(crop, active),
            file,
            development,
        })
    }

    pub(super) fn current(&self, inputs: &Inputs<'_>) -> bool {
        let project = &inputs.document.project;
        let Ok(source) = project.source(self.source) else {
            return false;
        };
        inputs.file(self.source).is_ok_and(|file| file == self.file)
            && source.crop == self.before
            && inputs
                .selected
                .as_ref()
                .is_none_or(|photo| photo.id != self.source || photo.effective_crop == self.before)
            && inputs
                .document
                .source_input(self.source)
                .and_then(|input| input.known_development().cloned())
                .is_ok_and(|development| development == self.development)
    }

    pub(super) fn crop(&self) -> Crop {
        self.draft
            .unwrap_or_else(|| Crop::from_region(self.development.layout.active_area.into()))
    }

    fn crop_current(&self, inputs: &Inputs<'_>) -> bool {
        inputs
            .document
            .project
            .source(self.source)
            .is_ok_and(|source| source.crop == self.before)
            && inputs
                .selected
                .as_ref()
                .is_none_or(|photo| photo.id != self.source || photo.effective_crop == self.before)
    }

    pub(super) fn preview_problem(
        &self,
        inputs: &Inputs<'_>,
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

    fn loaded_matches(&self, inputs: &Inputs<'_>) -> bool {
        inputs
            .selected
            .as_ref()
            .filter(|photo| photo.id == self.source)
            .and_then(|photo| photo.loaded.as_ref())
            .is_none_or(|loaded| {
                loaded.file == &self.file
                    && loaded.development == &self.development
                    && loaded.area == Rect::from(self.development.layout.active_area)
            })
    }
}

#[derive(Clone)]
struct PreviewEvidence {
    project: Arc<Project>,
    path: Option<std::path::PathBuf>,
    developments: Arc<crate::development_metadata::Metadata>,
    current: bool,
}

#[derive(Clone)]
pub(in crate::editor) struct Draft {
    spatial: Arc<Metadata>,
    roll_photos: HashSet<SourceId>,
    preview_evidence: RefCell<Option<PreviewEvidence>>,
    #[cfg(test)]
    validations: std::cell::Cell<usize>,
    pub(super) scope: &'static str,
    pub(super) attempted: usize,
    pub(super) summary: String,
    pub(super) entries: Vec<Entry>,
    pub(super) problems: Vec<(SourceId, String)>,
    pub(super) show_outline: bool,
}

impl Draft {
    pub(super) fn capture(
        inputs: &Inputs<'_>,
        photos: Vec<SourceId>,
        scope: &'static str,
        margin: f64,
    ) -> Self {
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
            roll_photos: inputs.document.project.source_ids().collect(),
            preview_evidence: RefCell::default(),
            #[cfg(test)]
            validations: Default::default(),
            scope,
            attempted,
            summary,
            entries,
            problems,
            show_outline: true,
        }
    }

    #[cfg(test)]
    pub(in crate::editor) fn validation_count(&self) -> usize {
        self.validations.get()
    }

    pub(super) fn belongs_to(&self, inputs: &Inputs<'_>) -> bool {
        #[cfg(test)]
        self.validations.set(self.validations.get() + 1);
        let ids = inputs.document.project.source_ids();
        self.roll_photos.len() == ids.len()
            && ids.into_iter().all(|id| self.roll_photos.contains(&id))
            && Arc::ptr_eq(&self.spatial, &inputs.spatial)
            && inputs.spatial_matches(&self.spatial)
    }

    /// Reuse source validation across paints of the same accepted evidence. Apply checks live inputs.
    pub(super) fn preview_current(&self, inputs: &Inputs<'_>) -> bool {
        if !Arc::ptr_eq(&self.spatial, &inputs.spatial) {
            return false;
        }
        let document = &inputs.document.state;
        let project = document.project.snapshot();
        let mut memo = self.preview_evidence.borrow_mut();
        if let Some(known) = memo.as_ref()
            && Arc::ptr_eq(&known.project, &project)
            && known.path == document.path
            && (Arc::ptr_eq(&known.developments, &document.development_metadata)
                || known.developments == document.development_metadata)
        {
            return known.current;
        }
        let current = self.belongs_to(inputs);
        *memo = Some(PreviewEvidence {
            project,
            path: document.path.clone(),
            developments: document.development_metadata.clone(),
            current,
        });
        current
    }

    pub(super) fn preview_valid(&self, inputs: &Inputs<'_>) -> bool {
        self.preview_current(inputs)
            && !self.entries.is_empty()
            && self.entries.iter().all(|entry| {
                entry.crop_current(inputs)
                    && !self.problems.iter().any(|(id, _)| *id == entry.source)
            })
    }

    pub(super) fn valid(&self, inputs: &Inputs<'_>) -> bool {
        self.belongs_to(inputs)
            && !self.entries.is_empty()
            && self.entries.iter().all(|entry| {
                entry.current(inputs) && !self.problems.iter().any(|(id, _)| *id == entry.source)
            })
    }

    pub(super) fn candidate(&self, inputs: &Inputs<'_>) -> Result<Arc<Project>, Rejection> {
        if !self.valid(inputs) {
            return Err(Rejection::batch(Error::UnusableSample(
                "document, crops or measurements changed",
            )));
        }

        let mut candidate = inputs.document.project.clone();
        for entry in &self.entries {
            let reject = |error| Rejection::photo(entry.source, error);
            if !inputs.loaded_source_matches(entry.source, &entry.file) {
                return Err(reject(Error::UnusableSample(
                    "a source changed since the proposal",
                )));
            }
            if let Some(crop) = entry.draft {
                crop.region(entry.development.layout.active_area.into())
                    .map_err(reject)?;
            }
            let source = candidate.source_mut(entry.source).map_err(reject)?;
            source.crop = entry.draft;
        }
        Ok(candidate.snapshot())
    }

    pub(super) fn problem(
        &self,
        inputs: &Inputs<'_>,
        id: SourceId,
        check_loaded: bool,
    ) -> Option<String> {
        let entry = self.entries.iter().find(|entry| entry.source == id);
        let problem = self.problems.iter().find(|(source, _)| *source == id);
        if (entry.is_some() || problem.is_some()) && !self.preview_current(inputs) {
            return Some("Crop proposals are out of date".into());
        }
        entry
            .and_then(|entry| entry.preview_problem(inputs, check_loaded))
            .map(str::to_owned)
            .or_else(|| problem.map(|(_, reason)| reason.clone()))
    }

    pub(super) fn record_problem(&mut self, source: SourceId, reason: String) {
        if let Some((_, old)) = self.problems.iter_mut().find(|(id, _)| *id == source) {
            *old = reason;
        } else {
            self.problems.push((source, reason));
        }
    }

    pub(super) fn selected_entry(&self, inputs: &Inputs<'_>) -> Option<&Entry> {
        let id = inputs.selected.as_ref()?.id;
        self.entries
            .iter()
            .find(|entry| entry.source == id)
            .filter(|entry| entry.preview_problem(inputs, true).is_none())
    }
}

#[derive(Debug)]
pub(super) struct Rejection {
    pub(super) source: Option<SourceId>,
    pub(super) error: Error,
}

impl Rejection {
    pub(super) fn batch(error: Error) -> Self {
        Self {
            source: None,
            error,
        }
    }

    fn photo(source: SourceId, error: Error) -> Self {
        Self {
            source: Some(source),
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

    #[test]
    fn browsing_reuses_the_review_checks_until_supporting_inputs_change() {
        let (mut editor, _directory) = super::super::tests::fixture();
        let document = &mut editor.document;
        let ids: Vec<_> = document.project.source_ids().collect();
        let first = Inputs::new(document, None);
        let draft = Draft::capture(&first, ids.clone(), "Whole roll", 0.);
        assert!(draft.preview_valid(&first));
        assert!(
            first.spatial_inputs.get().is_some(),
            "first presentation checks evidence"
        );

        for &id in &ids {
            let visit = Inputs::new(
                document,
                Some(SelectedPhoto {
                    id,
                    effective_crop: None,
                    loaded: None,
                }),
            );
            assert!(draft.preview_valid(&visit));
            assert!(
                visit.spatial_inputs.get().is_none(),
                "browsing must not capture the roll's spatial inputs again"
            );
        }

        document.project.source_mut(ids[1]).unwrap().path = "replaced.ARW".into();
        let changed = Inputs::new(document, None);
        assert!(!draft.preview_valid(&changed));
        assert!(changed.spatial_inputs.get().is_some());
        assert!(draft.candidate(&changed).is_err());
    }

    #[test]
    fn review_candidate_preserves_order_and_only_crops_captured_targets() {
        let (mut editor, _directory) = super::super::tests::fixture();
        let document = &mut editor.document;
        let mut order = document.project.source_ids().collect::<Vec<_>>();
        let (target, peer) = (order[0], order[1]);
        let draft = Draft::capture(
            &Inputs::new(document, None),
            vec![target],
            "Selection",
            framing::DEFAULT_MARGIN_PERCENT,
        );

        order.swap(0, 1);
        document.project.reorder_photos(&order).unwrap();
        let inputs = Inputs::new(document, None);
        let candidate = draft.candidate(&inputs).unwrap();
        assert!(candidate.source_ids().eq(order));
        assert!(candidate.source(target).unwrap().crop.is_some());
        assert_eq!(candidate.source(peer).unwrap().crop, None);
        assert_eq!(document.project.source(target).unwrap().crop, None);

        let selected = SelectedPhoto {
            id: target,
            effective_crop: Some(Crop::from_region([200, 150, 100, 90].into())),

            loaded: None,
        };
        let inputs = Inputs::new(document, Some(selected));
        assert!(
            draft.candidate(&inputs).is_err(),
            "a changed effective crop invalidates the proposal"
        );

        let foreign_file = FileKey::from_locator(std::path::Path::new("foreign.ARW"));
        let physical = document.source_input(target).unwrap();
        let development = physical.known_development().unwrap();
        let selected = SelectedPhoto {
            id: target,
            effective_crop: None,

            loaded: Some(LoadedPhoto {
                file: &foreign_file,
                development,
                area: development.layout.active_area.into(),
            }),
        };
        let inputs = Inputs::new(document, Some(selected));
        assert!(
            draft.valid(&inputs),
            "the captured evidence itself is still current"
        );
        assert_eq!(draft.candidate(&inputs).unwrap_err().source, Some(target));

        document.project.remove_from_filmstrip(peer).unwrap();
        let inputs = Inputs::new(document, None);
        assert!(
            draft.candidate(&inputs).is_err(),
            "even an untargeted photo is part of captured roll membership"
        );
    }
}
