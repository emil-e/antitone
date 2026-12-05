use crate::{
    Error, auto_crop as framing,
    crop::Crop,
    editor::document::Document,
    project::{Project, SourceId},
    raw::Rect,
    source::Development,
    source::{FileKey, Initialization},
    spatial_metadata::{Input, Metadata},
};
use std::{cell::OnceCell, collections::HashSet, sync::Arc};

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
    pub(super) document: &'a Document,
    pub(super) selected: Option<SelectedPhoto<'a>>,
    spatial: Arc<Metadata>,
    initialization: &'a Initialization,
    spatial_inputs: OnceCell<Vec<Input>>,
}

impl<'a> Inputs<'a> {
    pub(super) fn new(
        document: &'a Document,
        selected: Option<SelectedPhoto<'a>>,
        spatial: Arc<Metadata>,
        initialization: &'a Initialization,
    ) -> Self {
        Self {
            document,
            selected,
            spatial,
            initialization,
            spatial_inputs: OnceCell::new(),
        }
    }

    fn spatial_matches(&self, metadata: &Metadata) -> bool {
        let inputs = self.spatial_inputs.get_or_init(|| {
            let mut document = self.document.clone();
            document.capture_initialization(self.initialization);
            document.spatial_inputs()
        });
        metadata.matching(&self.document.project, inputs) == *metadata
    }

    pub(super) fn loaded_source_matches(&self, id: SourceId, file: &FileKey) -> bool {
        let loaded = self
            .selected
            .as_ref()
            .filter(|photo| photo.id == id)
            .and_then(|photo| photo.loaded.as_ref());
        loaded.is_none_or(|loaded| {
            self.document
                .source_input(id, self.initialization)
                .and_then(|input| input.record())
                .is_ok_and(|source| {
                    loaded.development == &source.development
                        && loaded.area == Rect::from(source.development.layout.active_area)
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
            .source_input(id, inputs.initialization)?
            .record()?
            .development;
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
                .source_input(self.source, inputs.initialization)
                .and_then(|input| input.record())
                .is_ok_and(|resolved| resolved.development == self.development)
    }

    pub(super) fn crop(&self) -> Crop {
        self.draft
            .unwrap_or_else(|| Crop::from_region(self.development.layout.active_area.into()))
    }
}

#[derive(Clone)]
pub(in crate::editor) struct Draft {
    spatial: Arc<Metadata>,
    roll_photos: HashSet<SourceId>,
    pub(super) scope: &'static str,
    pub(super) attempted: usize,
    pub(super) summary: String,
    pub(super) entries: Vec<Entry>,
    problems: Vec<(SourceId, String)>,
    pub(super) reveal_controls: bool,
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
            scope,
            attempted,
            summary,
            entries,
            problems,
            reveal_controls: true,
            show_outline: true,
        }
    }

    pub(super) fn belongs_to(&self, inputs: &Inputs<'_>) -> bool {
        let ids = inputs.document.project.source_ids();
        self.roll_photos.len() == ids.len()
            && ids.into_iter().all(|id| self.roll_photos.contains(&id))
            && Arc::ptr_eq(&self.spatial, &inputs.spatial)
            && inputs.spatial_matches(&self.spatial)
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
            candidate.source_mut(entry.source).map_err(reject)?.crop = entry.draft;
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
        if (entry.is_some() || problem.is_some()) && !self.belongs_to(inputs) {
            return Some("Crop proposals are out of date".into());
        }
        if let Some(entry) = entry {
            if !entry.current(inputs) {
                return Some("Crop proposal is out of date".into());
            }
            if check_loaded && !inputs.loaded_source_matches(id, &entry.file) {
                return Some("Loaded photo no longer matches the crop proposal".into());
            }
        }
        problem.map(|(_, reason)| reason.clone())
    }

    pub(super) fn record_problem(&mut self, source: SourceId, reason: String) {
        if let Some((_, old)) = self.problems.iter_mut().find(|(id, _)| *id == source) {
            *old = reason;
        } else {
            self.problems.push((source, reason));
        }
    }

    pub(super) fn margin_entry(&self, inputs: &Inputs<'_>) -> Option<&Entry> {
        let id = inputs.selected.as_ref()?.id;
        self.entries
            .iter()
            .find(|entry| entry.source == id)
            .filter(|entry| entry.current(inputs) && inputs.loaded_source_matches(id, &entry.file))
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
    fn review_candidate_preserves_order_and_only_crops_captured_targets() {
        let (editor, _directory) = super::super::tests::fixture();
        let mut document = editor.document.capture();
        let spatial = editor.document.spatial.ready();
        let mut order = document.project.source_ids().collect::<Vec<_>>();
        let (target, peer) = (order[0], order[1]);
        let initialization = Initialization::default();
        let draft = Draft::capture(
            &Inputs::new(&document, None, spatial.clone(), &initialization),
            vec![target],
            "Selection",
            framing::DEFAULT_MARGIN_PERCENT,
        );

        order.swap(0, 1);
        document.project.reorder_photos(&order).unwrap();
        let inputs = Inputs::new(&document, None, spatial.clone(), &initialization);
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
        let inputs = Inputs::new(&document, Some(selected), spatial.clone(), &initialization);
        assert!(
            draft.candidate(&inputs).is_err(),
            "a changed effective crop invalidates the proposal"
        );

        let foreign_file = FileKey::from_locator(std::path::Path::new("foreign.ARW"));
        let resolved = document
            .source_input(target, &initialization)
            .unwrap()
            .record()
            .unwrap();
        let development = &resolved.development;
        let selected = SelectedPhoto {
            id: target,
            effective_crop: None,
            loaded: Some(LoadedPhoto {
                file: &foreign_file,
                development,
                area: development.layout.active_area.into(),
            }),
        };
        let inputs = Inputs::new(&document, Some(selected), spatial.clone(), &initialization);
        assert!(
            draft.valid(&inputs),
            "the captured evidence itself is still current"
        );
        assert_eq!(draft.candidate(&inputs).unwrap_err().source, Some(target));

        document.project.remove_from_filmstrip(peer).unwrap();
        let inputs = Inputs::new(&document, None, spatial, &initialization);
        assert!(
            draft.candidate(&inputs).is_err(),
            "even an untargeted photo is part of captured roll membership"
        );
    }
}
