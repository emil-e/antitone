//! Project versions share a photograph's discoveries until persistence takes a snapshot.
#[cfg(test)]
use super::{Editor, history};
use crate::{
    Error,
    photo_acquisition::{PhotoFacts, development_request},
    project::{Project, Save, Source, SourceId},
    source::{Development, FileKey, SourceKey},
};

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

impl crate::thumbnails::ThumbnailSourceKey {
    pub(in crate::editor) fn for_document(source: &Source, document: &Document) -> Self {
        Self {
            id: source.id,
            facts: document.photo_facts(source),
            mode: crate::photo_acquisition::development_request(&document.project.input).mode,
        }
    }
}

mod ids;
type Result<T, E = Error> = std::result::Result<T, E>;

fn failure(error: impl std::fmt::Display) -> Error {
    Error::Project(error.to_string())
}

#[derive(Clone)]
pub(super) struct Document {
    pub project: super::editing::ProjectVersion,
    pub(super) ids: ids::Ids,
    pub path: Option<PathBuf>,
    pub spatial_metadata: Arc<crate::spatial_metadata::Metadata>,
    saved: super::editing::ProjectVersion,

    // Keep identities for undo; each record locator follows project-path rebasing on Save As.
    source_files: std::collections::HashMap<SourceId, (PathBuf, Arc<PhotoFacts>)>,
    #[cfg(test)]
    pub(super) fixture_directory: Option<Arc<tempfile::TempDir>>,
    #[cfg(test)]
    pub(super) write_observer: Option<Arc<super::save::WriteObserver>>,
}

pub(super) fn registered_recipe(
    project: &Project,
    source: &Source,
    facts: &PhotoFacts,
) -> Result<crate::image_recipe::ImageRecipe> {
    project.image_recipe_with_reference(
        source,
        facts.binding(development_request(&project.input).mode)?,
        facts.reference.get().cloned(),
        facts.initial_orientation(),
    )
}

impl Default for Document {
    fn default() -> Self {
        let project = super::editing::ProjectVersion::from(Project::default());
        Self {
            saved: project.clone(),
            project,
            ids: Default::default(),
            path: None,
            spatial_metadata: Arc::default(),
            source_files: Default::default(),
            #[cfg(test)]
            fixture_directory: None,
            #[cfg(test)]
            write_observer: None,
        }
    }
}

impl Document {
    pub(super) fn require_registrations(&self) -> Result<()> {
        for source in &self.project.sources {
            if self
                .source_files
                .get(&source.id)
                .is_none_or(|(path, _)| path != &source.path)
                || source.starting_ev.is_some()
            {
                return Err(Error::InvalidParameter("missing photo registration"));
            }
        }
        Ok(())
    }

    /// An edit can add registrations, but Undo may still need any of the
    /// previous ones, including photos absent from the current roll.
    pub(super) fn require_successor(&self, candidate: &Self) -> Result<()> {
        candidate.require_registrations()?;
        if self.path != candidate.path
            || self.source_files.iter().any(|(id, (path, facts))| {
                candidate
                    .source_files
                    .get(id)
                    .is_none_or(|(next, registered)| {
                        path != next || !Arc::ptr_eq(facts, registered)
                    })
            })
        {
            return Err(Error::InvalidParameter("document registrations changed"));
        }
        Ok(())
    }

    /// The file worker has resolved the destination once, including registrations
    /// absent from this version but still reachable through Undo or Redo.
    pub(super) fn adopt_written_locators(&self, project: &mut Project) {
        for source in &mut project.sources {
            source.path.clone_from(&self.source_files[&source.id].0);
        }
    }

    pub(super) fn accept_written(&mut self, written: Self) {
        if self.path != written.path {
            written.adopt_written_locators(&mut self.project);
            for (id, (locator, _)) in &mut self.source_files {
                locator.clone_from(&written.source_files[id].0);
            }
        }
        self.path = written.path;
        self.saved = written.saved;
    }
}

#[cfg(test)]
impl Document {
    /// Seed the allocator when a test installs synthetic records directly.
    pub(super) fn seed_fixture_ids(&self, source: SourceId) {
        self.ids.registered(self.project.source(source).unwrap());
    }

    /// Geometry for test fixtures, including explicitly inspected cold RAWs.
    pub(super) fn fixture_area(&self, id: SourceId) -> [u32; 4] {
        let facts = self.photo_facts(self.project.source(id).unwrap());
        let mode = development_request(&self.project.input).mode;
        let alternate = if self.project.input.is_negative() {
            crate::source::DevelopmentWhiteBalance::AsShot
        } else {
            crate::source::DevelopmentWhiteBalance::Unity
        };
        facts
            .development(mode)
            .or_else(|_| facts.development(alternate))
            .map(|value| value.layout.active_area)
            .unwrap_or_else(|_| {
                let photos = crate::photo_acquisition::Photos {
                    sources: crate::source::SourceLoader::new().provider(None),
                };
                pollster::block_on(photos.source_key(facts.file.path(), &facts, mode))
                    .unwrap()
                    .development()
                    .layout
                    .active_area
            })
    }

    pub(super) fn inspect_fixture(
        &self,
        id: SourceId,
        sources: Arc<dyn crate::source::SourceProvider>,
    ) {
        let facts = self.photo_facts(self.project.source(id).unwrap());
        pollster::block_on(crate::photo_acquisition::Photos { sources }.source_key(
            &self.source_path(id).unwrap(),
            &facts,
            development_request(&self.project.input).mode,
        ))
        .unwrap();
    }

    /// Register a fixture with its declared development.
    pub fn register_with_development(
        &mut self,
        mut source: Source,
        area: [u32; 4],
        white_balance: [f64; 4],
    ) -> Result<SourceId> {
        source.orientation.get_or_insert_default();
        let development = crate::source::Development::synthetic(
            crate::photo_acquisition::development_request(&self.project.input).mode,
            white_balance,
            area,
            glam::DMat3::IDENTITY.to_cols_array_2d(),
        );
        self.register_resolved(source, development)
    }
}

impl Document {
    #[cfg(test)]
    pub fn file_key(&self, path: &Path) -> FileKey {
        self.project
            .sources
            .iter()
            .find(|source| {
                self.source_path(source.id)
                    .is_ok_and(|resolved| resolved == path)
            })
            .map(|source| self.photo_facts(source).file.clone())
            .unwrap_or_else(|| FileKey::from_locator(path))
    }

    pub(super) fn photo_facts(&self, source: &Source) -> Arc<PhotoFacts> {
        if let Some((locator, facts)) = self.source_files.get(&source.id)
            && *locator == source.path
        {
            return facts.clone();
        }
        let path = self
            .source_path(source.id)
            .unwrap_or_else(|_| source.path.clone());
        Arc::new(PhotoFacts::new(
            FileKey::from_locator(&path),
            source.starting_ev,
        ))
    }

    pub(super) fn photo_orientation_for(
        &self,
        source: &crate::project::Source,
    ) -> crate::geometry::Orientation {
        source
            .orientation
            .or_else(|| self.photo_facts(source).initial_orientation())
            .unwrap_or_default()
    }

    pub(super) fn known_development(&self, id: SourceId) -> Result<Development> {
        self.photo_facts(self.project.source(id)?)
            .development(development_request(&self.project.input).mode)
            .cloned()
    }

    pub(super) fn source_key(&self, id: SourceId) -> Result<SourceKey> {
        let facts = self.photo_facts(self.project.source(id)?);
        facts.known_key(
            &self.source_path(id)?,
            development_request(&self.project.input).mode,
        )
    }

    pub(super) fn capture_source_files(&mut self) -> Result<()> {
        self.source_files = self
            .project
            .sources
            .iter()
            .map(|source| {
                let file = FileKey::new(&self.source_path(source.id)?);
                let facts = match self.source_files.get(&source.id) {
                    Some((_, known)) if known.file == file => known.clone(),
                    // A relocated project can supply a new physical identity for the same saved photo.
                    previous => {
                        let facts = PhotoFacts::new(file, source.starting_ev);
                        if let Some(reference) =
                            previous.and_then(|(_, known)| known.reference.get())
                        {
                            let _ = facts.reference.set(reference.clone());
                        }
                        Arc::new(facts)
                    }
                };
                Ok((source.id, (source.path.clone(), facts)))
            })
            .collect::<Result<_>>()?;
        Ok(())
    }

    /// Save owns the facts known at dispatch, not discoveries made while the writer waits.
    pub(super) fn freeze_for_save(&mut self) {
        for source in &self.project.sources {
            if let Some((_, facts)) = self.source_files.get_mut(&source.id) {
                Arc::make_mut(facts);
            }
        }
    }

    fn rebase_source_files(&mut self, old: Option<&Path>, new: Option<&Path>) {
        if old == new {
            return;
        }
        let old_parent = old.and_then(Path::parent).unwrap_or(Path::new("."));
        let new_parent = new.and_then(Path::parent).unwrap_or(Path::new("."));
        for (locator, _) in self.source_files.values_mut() {
            if locator.is_relative() {
                *locator = rebase_relative(locator, old_parent, new_parent)
                    .unwrap_or_else(|_| old_parent.join(&*locator));
            }
        }
    }

    pub(super) fn repairs(&self, id: SourceId) -> Option<&crate::repair::RepairSet> {
        let repairs = &self.project.source(id).ok()?.repairs;
        (!repairs.repairs().is_empty()).then_some(repairs)
    }

    pub(super) fn image_recipe(&self, id: SourceId) -> Result<crate::image_recipe::ImageRecipe> {
        self.image_recipe_in(&self.project, id)
    }

    pub(super) fn image_recipe_in(
        &self,
        project: &Project,
        id: SourceId,
    ) -> Result<crate::image_recipe::ImageRecipe> {
        let source = project.source(id)?;
        registered_recipe(project, source, &self.photo_facts(source))
    }

    #[cfg(test)]
    pub(super) fn exposure_slot(
        &self,
        id: SourceId,
    ) -> &std::sync::OnceLock<crate::exposure_reference::ReferenceExposure> {
        &self.source_files.get(&id).unwrap().1.reference
    }

    pub fn dirty(&self) -> bool {
        self.project != self.saved
    }

    pub fn spatial_inputs(&self) -> Vec<crate::spatial_metadata::Input> {
        self.project
            .sources
            .iter()
            .filter_map(|source| {
                let facts = self.photo_facts(source);
                Some(crate::spatial_metadata::Input {
                    source: source.id,
                    source_path: facts.file.path().to_path_buf(),
                    development: facts
                        .development(development_request(&self.project.input).mode)
                        .ok()?
                        .clone(),
                    correction: None,
                })
            })
            .collect()
    }

    pub fn ready_spatial_metadata(&self) -> crate::spatial_metadata::Metadata {
        self.spatial_metadata
            .matching(&self.project, &self.spatial_inputs())
    }

    pub fn source_path(&self, id: SourceId) -> Result<PathBuf> {
        self.project
            .resolve_path(id, self.path.as_deref().unwrap_or(Path::new(".")))
    }

    pub fn find_source(&self, path: &Path) -> Option<SourceId> {
        self.project.sources.iter().find_map(|source| {
            self.source_path(source.id)
                .ok()
                .filter(|candidate| same_path(candidate, path))
                .map(|_| source.id)
        })
    }

    pub fn open(path: &Path) -> Result<Self> {
        let path = absolute(path)?;
        let project = Project::load(&path)?;
        let mut document = Self {
            ids: ids::Ids::opened(&project),
            project: project.into(),
            path: Some(path),
            ..Default::default()
        };
        document.capture_source_files()?;
        // Recorded exposure belongs to the registration, not to the editable history.
        for source in &mut document.project.sources {
            source.starting_ev = None;
        }
        document.saved = document.project.clone();
        Ok(document)
    }

    /// Prepare test fixtures that need already-inspected photos without running the editor.
    #[cfg(test)]
    pub fn import(&mut self, paths: &[PathBuf]) -> Result<()> {
        for path in paths {
            if self.find_source(path).is_none() {
                let (photo, development, _) = open_source(
                    path,
                    crate::photo_acquisition::development_request(&self.project.input),
                )?;
                self.register_resolved(photo, development)?;
            }
        }
        Ok(())
    }

    pub fn import_with_progress(
        &mut self,
        paths: &[PathBuf],
        cancelled: &crate::cancellation::Cancellation,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<()> {
        progress(0, paths.len());
        for (index, path) in paths.iter().enumerate() {
            if cancelled.is_cancelled() {
                return Err(Error::Cancelled);
            }
            if self.find_source(path).is_none() {
                if std::fs::metadata(path).is_ok_and(|entry| !entry.is_file()) {
                    return Err(failure(format!("Not a file: {}", path.display())));
                }
                self.register(Source::new(absolute(path)?))?;
            }
            progress(index + 1, paths.len());
        }
        if cancelled.is_cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn register_resolved(
        &mut self,
        source: Source,
        development: Development,
    ) -> Result<SourceId> {
        let id = self.register(source)?;
        self.record_development(id, development);
        Ok(id)
    }

    #[cfg(test)]
    pub(super) fn record_development(
        &mut self,
        source: SourceId,
        development: crate::source::Development,
    ) {
        let previous = self.photo_facts(self.project.source(source).unwrap());
        let facts = PhotoFacts::new(previous.file.clone(), None);
        if let Some(reference) = previous.reference.get() {
            facts.reference.set(reference.clone()).unwrap();
        }
        use crate::source::DevelopmentWhiteBalance::{AsShot, Unity};
        for mode in [Unity, AsShot] {
            if mode != development.mode
                && let Ok(value) = previous.development(mode)
            {
                facts.bind(value.clone()).unwrap();
            }
        }
        facts.bind(development).unwrap();
        self.source_files.insert(
            source,
            (
                self.project.source(source).unwrap().path.clone(),
                Arc::new(facts),
            ),
        );
    }

    pub fn register(&mut self, mut source: Source) -> Result<SourceId> {
        let id = self.ids.source(&self.project)?;
        let starting_ev = source.starting_ev.take();
        self.project.add_source_with_id(id, source)?;
        let source = self.project.source(id)?;
        self.ids.registered(source);
        let file = FileKey::new(&self.source_path(id)?);
        self.source_files.insert(
            id,
            (
                source.path.clone(),
                Arc::new(PhotoFacts::new(file, starting_ev)),
            ),
        );
        Ok(id)
    }

    pub fn save(&self, path: &Path, policy: Save) -> Result<Self> {
        let path = absolute(path)?;
        // Keep Save-in-place available for existing JSON-named projects.
        if !path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("antitone") || extension.eq_ignore_ascii_case("json")
        }) {
            return Err(failure(
                "project destination must use an .antitone extension",
            ));
        }
        let mut candidate = self.clone();
        for source in &mut candidate.project.sources {
            let resolved = self.source_path(source.id)?;
            if same_path(&path, &resolved) {
                return Err(failure("project destination is an input RAW"));
            }
            if self.path.as_ref() != Some(&path) && source.path.is_relative() {
                let old_parent = self
                    .path
                    .as_ref()
                    .and_then(|path| path.parent())
                    .unwrap_or(Path::new("."));
                source.path = rebase_relative(
                    &source.path,
                    old_parent,
                    path.parent().expect("absolute destination parent"),
                )?;
            }
        }

        candidate.spatial_metadata = Arc::new(self.ready_spatial_metadata());
        candidate.rebase_source_files(self.path.as_deref(), Some(&path));
        let snapshot = candidate.persisted_project();
        #[cfg(test)]
        if let Some(observer) = &self.write_observer {
            observer(super::save::WritePhase::BeforeWrite);
        }
        snapshot.save(&path, policy)?;
        #[cfg(test)]
        if let Some(observer) = &self.write_observer {
            observer(super::save::WritePhase::Published);
        }

        candidate.path = Some(path);
        candidate.saved = candidate.project.clone();
        Ok(candidate)
    }

    pub(super) fn persisted_project(&self) -> super::editing::ProjectVersion {
        let mut project = self.project.clone();
        for source in &mut project.sources {
            let facts = self.photo_facts(source);
            source.orientation = source.orientation.or_else(|| facts.initial_orientation());
            if let Some(reference) = facts.reference.get() {
                source.starting_ev = Some(reference.ev());
            }
        }
        project
    }
}

pub(super) fn absolute(path: &Path) -> Result<PathBuf> {
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(failure)?.join(path)
    })
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(a), Ok(b)) = (absolute(a), absolute(b))
        && a == b
    {
        return true;
    }
    // Missing source records are valid; canonical paths only supplement locator equality.
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

pub(super) fn rebase_project(project: &mut Project, old: Option<&Path>, new: Option<&Path>) {
    if old == new {
        return;
    }
    let old_parent = old.and_then(Path::parent).unwrap_or(Path::new("."));
    let new_parent = new.and_then(Path::parent).unwrap_or(Path::new("."));
    for source in &mut project.sources {
        if source.path.is_relative() {
            // Resolve directories without requiring the photo itself to exist.
            source.path = rebase_relative(&source.path, old_parent, new_parent)
                .unwrap_or_else(|_| old_parent.join(&source.path));
        }
    }
}

fn rebase_relative(path: &Path, old_parent: &Path, new_parent: &Path) -> Result<PathBuf> {
    let directory = |path: &Path| match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => absolute(path),
        Err(error) => Err(failure(error)),
    };
    let target = directory(old_parent)?.join(path);
    let base = directory(new_parent)?;
    let target_parts: Vec<_> = target.components().collect();
    let base_parts: Vec<_> = base.components().collect();
    if target_parts.first() != base_parts.first() {
        return Ok(target);
    }
    let shared = target_parts
        .iter()
        .zip(&base_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in &base_parts[shared..] {
        relative.push("..");
    }
    for part in &target_parts[shared..] {
        relative.push(part.as_os_str());
    }
    Ok(relative)
}

#[cfg(test)]
pub(super) fn open_source(
    path: &Path,
    request: crate::source::DevelopmentRequest,
) -> Result<(Source, Development, crate::raw::RawFile)> {
    let path = absolute(path)?;
    let (header, development) = Development::read_header(&path, request)
        .map_err(|error| failure(format!("{}: {error}", path.display())))?;
    let mut source = Source::new(path);
    source.orientation = Some(crate::raw::photo_orientation(&header.metadata())?);
    Ok((source, development, header))
}

#[cfg(test)]
pub(super) fn read_source(
    path: &Path,
    request: crate::source::DevelopmentRequest,
) -> Result<Source> {
    open_source(path, request).map(|(source, _, _)| source)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;
