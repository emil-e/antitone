//! Project metadata snapshots, captured source facts and persistence.
#[cfg(test)]
use super::{Editor, history};
use crate::{
    Error,
    project::{Project, Save, Source, SourceId},
};

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(test)]
pub(super) use crate::photo_acquisition::open_source;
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
    pub exposure_metadata: Arc<crate::exposure_metadata::Metadata>,
    pub development_metadata: Arc<crate::development_metadata::Metadata>,
    saved: super::editing::ProjectVersion,

    // Keep identities for undo; each record locator follows project-path rebasing on Save As.
    source_files: std::collections::HashMap<SourceId, (PathBuf, crate::source::FileKey)>,
    #[cfg(test)]
    pub(super) fixture_directory: Option<Arc<tempfile::TempDir>>,
    #[cfg(test)]
    pub(super) write_observer: Option<Arc<super::save::WriteObserver>>,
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
            exposure_metadata: Arc::default(),
            development_metadata: Arc::default(),
            source_files: Default::default(),
            #[cfg(test)]
            fixture_directory: None,
            #[cfg(test)]
            write_observer: None,
        }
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
        self.development_metadata
            .entries
            .iter()
            .find(|entry| entry.source == id)
            .map(|entry| entry.development.layout.active_area)
            .unwrap_or_else(|| {
                let physical = self.source_input(id, &Default::default()).unwrap();
                pollster::block_on(
                    physical
                        .development()
                        .unwrap()
                        .acquire(&crate::source::SourceLoader::new()),
                )
                .unwrap()
                .layout
                .active_area
            })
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
        self.register_resolved(crate::photo_acquisition::ResolvedSource {
            source,
            development,
        })
    }
}

impl Document {
    pub fn file_key(&self, path: &Path) -> crate::source::FileKey {
        self.project
            .sources
            .iter()
            .find(|source| {
                self.source_path(source.id)
                    .is_ok_and(|resolved| resolved == path)
            })
            .and_then(|source| {
                self.source_files
                    .get(&source.id)
                    .filter(|(locator, _)| *locator == source.path)
            })
            .map(|(_, file)| file.clone())
            .unwrap_or_else(|| crate::source::FileKey::from_locator(path))
    }

    #[cfg(test)]
    pub fn source_key(&self, id: SourceId) -> Result<crate::source::SourceKey> {
        self.source_key_with(id, &Default::default())
    }

    pub(super) fn source_key_with(
        &self,
        id: SourceId,
        initialization: &crate::photo_acquisition::Initialization,
    ) -> Result<crate::source::SourceKey> {
        let (file, capture) = self.source_development(id, initialization)?;
        Ok(crate::source::SourceKey::from_file(
            file,
            capture.resolved()?.clone(),
        ))
    }

    pub(super) fn source_development(
        &self,
        id: SourceId,
        initialization: &crate::photo_acquisition::Initialization,
    ) -> Result<(
        crate::source::SourceFile,
        crate::development_metadata::Capture,
    )> {
        let source = self.project.source(id)?;
        let path = self.source_path(id)?;
        let file = self.file_key(&path);
        let mode = crate::photo_acquisition::development_request(&self.project.input).mode;
        let capture = initialization.developments.request(
            source,
            file.path(),
            mode,
            &self.development_metadata,
        );
        Ok((crate::source::SourceFile::new(path, file), capture))
    }

    pub(super) fn capture_source_files(&mut self) -> Result<()> {
        self.source_files = self
            .project
            .sources
            .iter()
            .map(|source| {
                let path = self.source_path(source.id)?;
                Ok((
                    source.id,
                    (source.path.clone(), crate::source::FileKey::new(&path)),
                ))
            })
            .collect::<Result<_>>()?;
        Ok(())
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

    pub(super) fn image_recipe(&self, id: SourceId) -> Result<crate::image_recipe::ImageRecipe> {
        let source = self.project.source(id)?;
        let origin = self.exposure_origin(id).expect("registered photo locator");
        let development = crate::development_metadata::Capture::for_source(
            source,
            &origin,
            crate::photo_acquisition::development_request(&self.project.input).mode,
            &self.development_metadata,
        );

        self.project.image_recipe_in(
            source,
            development.binding()?,
            self.reference_exposure(source).cloned(),
            self.project.film_and_paper_asset(),
            Some(development.orientation(source)?),
        )
    }

    pub(super) fn source_input(
        &self,
        id: SourceId,
        initialization: &crate::photo_acquisition::Initialization,
    ) -> Result<crate::photo_acquisition::CapturedInput> {
        let path = self.source_path(id)?;
        let file = self.file_key(&path);
        initialization.input(&self.project, id, path, file, &self.development_metadata)
    }

    pub(super) fn exposure_origin(&self, id: SourceId) -> Option<PathBuf> {
        self.source_path(id)
            .ok()
            .map(|path| self.file_key(&path).path().to_path_buf())
    }

    pub(super) fn exposure_slot(
        &self,
        initialization: &crate::photo_acquisition::Initialization,
        id: SourceId,
    ) -> Arc<std::sync::OnceLock<crate::exposure_reference::ReferenceExposure>> {
        initialization.exposures.memo(
            id,
            &self.exposure_origin(id).expect("registered photo locator"),
        )
    }

    pub(super) fn capture_initialization(
        &mut self,
        initialization: &crate::photo_acquisition::Initialization,
    ) {
        let mut metadata = self.exposure_metadata.as_ref().clone();
        for entry in initialization
            .exposures
            .snapshot(&self.project, |id| self.exposure_origin(id))
            .entries
        {
            metadata
                .entries
                .retain(|existing| existing.source != entry.source);
            metadata.entries.push(entry);
        }
        self.exposure_metadata = Arc::new(metadata.for_project(&self.project));
        let snapshot = initialization
            .developments
            .snapshot(&self.project, |id| self.exposure_origin(id));
        let developments = &mut Arc::make_mut(&mut self.development_metadata).entries;
        developments.retain(|entry| self.project.contains_source(entry.source));
        for entry in snapshot.entries {
            developments.retain(|existing| {
                existing.source != entry.source
                    || existing.development.mode != entry.development.mode
            });
            developments.push(entry);
        }
    }

    pub(super) fn reference_exposure(
        &self,
        source: &Source,
    ) -> Option<&crate::exposure_reference::ReferenceExposure> {
        self.exposure_metadata
            .entries
            .iter()
            .find(|entry| entry.source == source.id)
            .map(|entry| &entry.reference)
    }

    pub fn dirty(&self) -> bool {
        self.project != self.saved
    }

    pub fn spatial_inputs(&self) -> Vec<crate::spatial_metadata::Input> {
        self.spatial_inputs_with(&Default::default())
    }

    pub fn spatial_inputs_with(
        &self,
        initialization: &crate::photo_acquisition::Initialization,
    ) -> Vec<crate::spatial_metadata::Input> {
        self.project
            .sources
            .iter()
            .filter_map(|source| {
                Some(crate::spatial_metadata::Input {
                    source: source.id,
                    source_path: self
                        .file_key(&self.source_path(source.id).ok()?)
                        .path()
                        .to_path_buf(),
                    development: self
                        .source_input(source.id, initialization)
                        .ok()?
                        .known_development()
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

    /// Accept the written snapshot as a baseline, without replacing edits made since dispatch.
    pub fn accept_save(&mut self, saved: Self) {
        let old_path = self.path.clone();
        rebase_project(
            &mut self.project,
            self.path.as_deref(),
            saved.path.as_deref(),
        );

        self.path = saved.path;
        self.saved = saved.saved;
        let new_path = self.path.clone();
        self.rebase_source_files(old_path.as_deref(), new_path.as_deref());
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
        let mut project = Project::load(&path)?;
        let exposure_metadata = crate::exposure_metadata::Metadata::take_from_project(&mut project);
        let ids = ids::Ids::opened(&project);
        let project = super::editing::ProjectVersion::from(project);
        let mut document = Self {
            saved: project.clone(),
            project,
            ids,
            path: Some(path),
            spatial_metadata: Arc::default(),
            exposure_metadata: Arc::new(exposure_metadata),
            development_metadata: Arc::default(),
            source_files: Default::default(),
            #[cfg(test)]
            fixture_directory: None,
            #[cfg(test)]
            write_observer: None,
        };
        document.capture_source_files()?;
        Ok(document)
    }

    /// Prepare test fixtures that need already-inspected photos without running the editor.
    #[cfg(test)]
    pub fn import(&mut self, paths: &[PathBuf]) -> Result<()> {
        for path in paths {
            if self.find_source(path).is_none() {
                let (photo, _) = open_source(
                    path,
                    crate::photo_acquisition::development_request(&self.project.input),
                )?;
                self.register_resolved(photo)?;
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
        source: crate::photo_acquisition::ResolvedSource,
    ) -> Result<SourceId> {
        let id = self.register(source.source)?;
        self.record_development(id, source.development);
        Ok(id)
    }

    #[cfg(test)]
    pub(super) fn record_development(
        &mut self,
        source: SourceId,
        development: crate::source::Development,
    ) {
        let origin = self
            .exposure_origin(source)
            .expect("registered source locator");
        let entries = &mut Arc::make_mut(&mut self.development_metadata).entries;
        entries
            .retain(|entry| entry.source != source || entry.development.mode != development.mode);
        entries.push(crate::development_metadata::Entry {
            source,
            origin,
            development,
            initial_photo: None,
        });
    }

    pub fn register(&mut self, source: Source) -> Result<SourceId> {
        let id = self.ids.source(&self.project)?;
        self.project.add_source_with_id(id, source)?;
        self.ids.registered(self.project.source(id)?);
        let path = self.source_path(id)?;
        self.source_files.insert(
            id,
            (
                self.project.source(id)?.path.clone(),
                crate::source::FileKey::new(&path),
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

        let metadata = self.ready_spatial_metadata();
        let mut snapshot = candidate.project.clone();
        self.apply_acquired_facts(&mut snapshot);
        #[cfg(test)]
        if let Some(observer) = &self.write_observer {
            observer(super::save::WritePhase::BeforeWrite);
        }
        snapshot.save(&path, policy)?;
        #[cfg(test)]
        if let Some(observer) = &self.write_observer {
            observer(super::save::WritePhase::Published);
        }
        candidate.spatial_metadata = Arc::new(metadata);
        candidate.rebase_source_files(self.path.as_deref(), Some(&path));
        candidate.path = Some(path);
        candidate.saved = candidate.project.clone();
        Ok(candidate)
    }

    pub(super) fn apply_acquired_facts(&self, project: &mut Project) {
        for entry in &self.development_metadata.entries {
            if let Some(initial) = entry.initial_photo
                && self.exposure_origin(entry.source).as_ref() == Some(&entry.origin)
                && let Ok(source) = project.source_mut(entry.source)
            {
                initial.initialize_orientation(source);
            }
        }
        self.exposure_metadata.apply_to_project(project);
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
pub(super) fn read_source(
    path: &Path,
    request: crate::source::DevelopmentRequest,
) -> Result<Source> {
    open_source(path, request).map(|(source, _)| source.source)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;
