//! Project versions share a photograph's discoveries until persistence takes a snapshot.
#[cfg(test)]
use super::{Editor, history};
#[cfg(test)]
use crate::capture::CaptureInfo;
use crate::{
    Error,
    capture::FileKey,
    photo_acquisition::PhotoFacts,
    project::{Photo, PhotoId, Project, Save, Source},
    source_recipe::SourceKey,
};

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

impl crate::thumbnails::ThumbnailSourceKey {
    pub(in crate::editor) fn for_document(photo: &Photo, document: &Document) -> Self {
        Self {
            id: photo.id,
            facts: document.photo_facts(photo),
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

    // Undo can restore a photo after it leaves the filmstrip.
    registrations: std::collections::HashMap<PhotoId, Registration>,
    #[cfg(test)]
    pub(super) fixture_directory: Option<Arc<tempfile::TempDir>>,
    #[cfg(test)]
    pub(super) write_observer: Option<Arc<super::save::WriteObserver>>,
}

#[derive(Clone)]
struct Registration {
    source: Source,
    facts: Arc<PhotoFacts>,
}

impl Registration {
    /// Keep discoveries out of the editable project and its history.
    fn bind(source: &mut Source, project: Option<&Path>, previous: Option<&Self>) -> Self {
        let files = source.inputs(|capture| FileKey::new(&capture.resolve(project)));
        let recorded = source.take_starting_ev();
        let facts = match previous {
            Some(known) if known.facts.files() == &files && recorded.is_none() => {
                known.facts.clone()
            }
            _ => {
                let facts = PhotoFacts::from_files(files, recorded);
                if let Some(reference) = previous
                    .filter(|known| known.facts.files() == facts.files())
                    .and_then(|known| known.facts.reference.get())
                {
                    let _ = facts.reference.set(reference.clone());
                }
                Arc::new(facts)
            }
        };
        Self {
            source: source.clone(),
            facts,
        }
    }
}

pub(super) fn registered_recipe(
    project: &Project,
    photo: &Photo,
    facts: &PhotoFacts,
) -> Result<crate::image_recipe::ImageRecipe> {
    project.image_recipe_from_source(
        photo,
        facts.uncorrected_source()?,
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
            registrations: Default::default(),
            #[cfg(test)]
            fixture_directory: None,
            #[cfg(test)]
            write_observer: None,
        }
    }
}

impl Document {
    pub(super) fn require_registrations(&self) -> Result<()> {
        for photo in &self.project.photos {
            if self
                .registrations
                .get(&photo.id)
                .is_none_or(|registered| registered.source != photo.source)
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
            || self.registrations.iter().any(|(id, registered)| {
                candidate.registrations.get(id).is_none_or(|next| {
                    next.source != registered.source || !Arc::ptr_eq(&next.facts, &registered.facts)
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
        for photo in &mut project.photos {
            photo
                .source
                .clone_from(&self.registrations[&photo.id].source);
        }
    }

    pub(super) fn accept_written(&mut self, written: Self) {
        if self.path != written.path {
            written.adopt_written_locators(&mut self.project);
            for (id, registered) in &mut self.registrations {
                registered
                    .source
                    .clone_from(&written.registrations[id].source);
            }
        }
        self.path = written.path;
        self.saved = written.saved;
    }
}

#[cfg(test)]
impl Document {
    /// Seed the allocator when a test installs synthetic records directly.
    pub(super) fn seed_fixture_ids(&self, photo: PhotoId) {
        self.ids.registered(self.project.photo(photo).unwrap());
    }

    /// Geometry for test fixtures, including explicitly inspected cold RAWs.
    pub(super) fn fixture_area(&self, id: PhotoId) -> [u32; 4] {
        let facts = self.photo_facts(self.project.photo(id).unwrap());
        if let Ok(key) = facts.known_key() {
            return key.area();
        }
        let photos = crate::photo_acquisition::Photos {
            captures: crate::capture::CaptureLoader::new().provider(None),
        };
        pollster::block_on(photos.source_key(&facts))
            .unwrap()
            .area()
    }

    pub(super) fn inspect_fixture(
        &self,
        id: PhotoId,
        captures: Arc<dyn crate::capture::CaptureProvider>,
    ) {
        let facts = self.photo_facts(self.project.photo(id).unwrap());
        pollster::block_on(crate::photo_acquisition::Photos { captures }.source_key(&facts))
            .unwrap();
    }

    pub fn register_fixture(&mut self, mut photo: Photo, area: [u32; 4]) -> Result<PhotoId> {
        photo.orientation.get_or_insert_default();
        let info = CaptureInfo::synthetic(area, glam::DMat3::IDENTITY.to_cols_array_2d());
        self.register_resolved(photo, info)
    }
}

impl Document {
    #[cfg(test)]
    pub fn file_key(&self, path: &Path) -> FileKey {
        self.project
            .photos
            .iter()
            .find(|photo| {
                self.capture_path(photo.id)
                    .is_ok_and(|resolved| resolved == path)
            })
            .map(|photo| self.photo_facts(photo).files().first().clone())
            .unwrap_or_else(|| FileKey::new(path))
    }

    pub(super) fn photo_facts(&self, photo: &Photo) -> Arc<PhotoFacts> {
        if let Some(registered) = self.registrations.get(&photo.id)
            && registered.source == photo.source
        {
            return registered.facts.clone();
        }
        let files = photo
            .source
            .inputs(|capture| FileKey::new(&capture.resolve(self.path.as_deref())));
        Arc::new(PhotoFacts::from_files(files, photo.source.starting_ev()))
    }

    pub(super) fn originals(&self, id: PhotoId) -> Result<crate::photo_acquisition::Originals> {
        let photo = self.project.photo(id)?;
        Ok(self
            .photo_facts(photo)
            .originals(&self.project.input, photo.orientation))
    }

    pub(super) fn photo_orientation_for(
        &self,
        photo: &crate::project::Photo,
    ) -> crate::geometry::Orientation {
        photo
            .orientation
            .or_else(|| self.photo_facts(photo).initial_orientation())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn known_info(&self, id: PhotoId) -> Result<CaptureInfo> {
        Ok(self.capture_key(id)?.info().clone())
    }

    #[cfg(test)]
    pub(super) fn capture_key(&self, id: PhotoId) -> Result<crate::capture::CaptureKey> {
        match self.source_key(id)?.inputs() {
            crate::source_recipe::Inputs::Capture(key) => Ok(key.clone()),
            _ => Err(failure("expected a single-capture fixture")),
        }
    }

    pub(super) fn source_key(&self, id: PhotoId) -> Result<SourceKey> {
        let facts = self.photo_facts(self.project.photo(id)?);
        facts.known_key().cloned()
    }

    pub(super) fn register_photos(&mut self) {
        self.registrations = self
            .project
            .photos
            .iter_mut()
            .map(|photo| {
                let previous = self.registrations.get(&photo.id);
                let registration =
                    Registration::bind(&mut photo.source, self.path.as_deref(), previous);
                (photo.id, registration)
            })
            .collect();
    }

    /// Save owns the facts known at dispatch, not discoveries made while the writer waits.
    pub(super) fn freeze_for_save(&mut self) {
        for photo in &self.project.photos {
            if let Some(registered) = self.registrations.get_mut(&photo.id) {
                Arc::make_mut(&mut registered.facts);
            }
        }
    }

    pub(super) fn repairs(&self, id: PhotoId) -> Option<&crate::repair::RepairSet> {
        let repairs = &self.project.photo(id).ok()?.repairs;
        (!repairs.repairs().is_empty()).then_some(repairs)
    }

    pub(super) fn image_recipe(&self, id: PhotoId) -> Result<crate::image_recipe::ImageRecipe> {
        self.image_recipe_in(&self.project, id)
    }

    pub(super) fn image_recipe_in(
        &self,
        project: &Project,
        id: PhotoId,
    ) -> Result<crate::image_recipe::ImageRecipe> {
        let photo = project.photo(id)?;
        registered_recipe(project, photo, &self.photo_facts(photo))
    }

    #[cfg(test)]
    pub(super) fn exposure_slot(
        &self,
        id: PhotoId,
    ) -> &std::sync::OnceLock<crate::exposure_reference::ReferenceExposure> {
        &self.registrations[&id].facts.reference
    }

    pub fn dirty(&self) -> bool {
        self.project != self.saved
    }

    pub fn spatial_inputs(&self) -> Vec<crate::spatial_metadata::Input> {
        self.project
            .photos
            .iter()
            .filter_map(|photo| {
                let facts = self.photo_facts(photo);
                let area = facts.known_key().ok()?.area();
                Some(crate::spatial_metadata::Input {
                    photo: photo.id,
                    source: facts.files().map(|file| file.path().to_path_buf()),
                    area,
                    correction: None,
                })
            })
            .collect()
    }

    pub fn ready_spatial_metadata(&self) -> crate::spatial_metadata::Metadata {
        self.spatial_metadata
            .matching(&self.project, &self.spatial_inputs())
    }

    pub fn capture_path(&self, id: PhotoId) -> Result<PathBuf> {
        let capture = self.project.photo(id)?.source.first_capture();
        Ok(capture.resolve(self.path.as_deref()))
    }

    /// A link can move after registration. Writes must protect both the path
    /// saved in the project and the original still used by this document.
    pub(super) fn input_paths(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for photo in &self.project.photos {
            let facts = self.photo_facts(photo);
            for (capture, file) in photo.source.captures().zip(facts.files().leaves()) {
                let path = capture.resolve(self.path.as_deref());
                if path != file.path() {
                    paths.push(file.path().to_owned());
                }
                paths.push(path);
            }
        }
        paths
    }

    pub fn find_photo(&self, path: &Path) -> Option<PhotoId> {
        self.project.photos.iter().find_map(|photo| {
            photo
                .source
                .captures()
                .any(|capture| same_path(&capture.resolve(self.path.as_deref()), path))
                .then_some(photo.id)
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
        document.register_photos();
        document.saved = document.project.clone();
        Ok(document)
    }

    /// Prepare test fixtures that need already-inspected photos without running the editor.
    #[cfg(test)]
    pub fn import(&mut self, paths: &[PathBuf]) -> Result<()> {
        for path in paths {
            if self.find_photo(path).is_none() {
                let (photo, info) = open_photo(path)?;
                self.register_resolved(photo, info)?;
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
            if self.find_photo(path).is_none() {
                if std::fs::metadata(path).is_ok_and(|entry| !entry.is_file()) {
                    return Err(failure(format!("Not a file: {}", path.display())));
                }
                self.register(Photo::from_capture(absolute(path)?))?;
            }
            progress(index + 1, paths.len());
        }
        if cancelled.is_cancelled() {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn register_resolved(&mut self, photo: Photo, info: CaptureInfo) -> Result<PhotoId> {
        let id = self.register(photo)?;
        self.photo_facts(self.project.photo(id)?).bind(info)?;
        Ok(id)
    }

    #[cfg(test)]
    pub(super) fn record_info(&mut self, photo: PhotoId, info: CaptureInfo) {
        let previous = self.photo_facts(self.project.photo(photo).unwrap());
        let facts = PhotoFacts::new(previous.files().first().clone(), None);
        if let Some(reference) = previous.reference.get() {
            facts.reference.set(reference.clone()).unwrap();
        }
        facts.bind(info).unwrap();
        self.registrations.insert(
            photo,
            Registration {
                source: self.project.photo(photo).unwrap().source.clone(),
                facts: Arc::new(facts),
            },
        );
    }

    pub fn register(&mut self, mut photo: Photo) -> Result<PhotoId> {
        let id = self.ids.photo(&self.project)?;
        let registration = Registration::bind(&mut photo.source, self.path.as_deref(), None);
        self.project.add_photo_with_id(id, photo)?;
        self.ids.registered(self.project.photo(id)?);
        self.registrations.insert(id, registration);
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
        let old = self.path.as_deref();
        let new = Some(path.as_path());
        if self
            .input_paths()
            .iter()
            .any(|input| same_path(&path, input))
        {
            return Err(failure("project destination is an input RAW"));
        }
        for capture in candidate.project.captures_mut() {
            rebase(&mut capture.path, old, new)?;
        }

        candidate.spatial_metadata = Arc::new(self.ready_spatial_metadata());
        if old != new {
            for registered in candidate.registrations.values_mut() {
                rebase_source(&mut registered.source, old, new);
            }
        }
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
        for photo in &mut project.photos {
            let facts = self.photo_facts(photo);
            photo.orientation = photo.orientation.or_else(|| facts.initial_orientation());
            if let Some(reference) = facts.reference.get() {
                photo.source.set_starting_ev(Some(reference.ev()));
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
    // Photos with missing captures are valid; canonical paths only supplement locator equality.
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

pub(super) fn rebase_project(project: &mut Project, old: Option<&Path>, new: Option<&Path>) {
    for photo in &mut project.photos {
        rebase_source(&mut photo.source, old, new);
    }
}

fn rebase_source(source: &mut Source, old: Option<&Path>, new: Option<&Path>) {
    for capture in source.captures_mut() {
        if rebase(&mut capture.path, old, new).is_err() {
            capture.path = capture.resolve(old);
        }
    }
}

fn rebase(path: &mut PathBuf, old: Option<&Path>, new: Option<&Path>) -> Result<()> {
    if old != new && path.is_relative() {
        let old_parent = old.and_then(Path::parent).unwrap_or(Path::new("."));
        let new_parent = new.and_then(Path::parent).unwrap_or(Path::new("."));
        *path = rebase_relative(path, old_parent, new_parent)?;
    }
    Ok(())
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
pub(super) fn open_photo(path: &Path) -> Result<(Photo, CaptureInfo)> {
    use crate::capture::{CaptureLoader, CaptureProvider};

    let path = absolute(path)?;
    let request = FileKey::new(&path);
    let header = pollster::block_on(CaptureLoader::new().inspect(request))
        .map_err(|error| failure(format!("{}: {error}", path.display())))?;
    let mut photo = Photo::from_capture(path);
    let info = header.key().info().clone();
    photo.orientation = Some(crate::raw::photo_orientation_from_libraw_flip(
        header.capture_flip?,
    )?);
    Ok((photo, info))
}

#[cfg(test)]
pub(super) fn read_photo(path: &Path) -> Result<Photo> {
    open_photo(path).map(|(photo, _)| photo)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;
