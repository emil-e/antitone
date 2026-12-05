use super::*;
use crate::project::Project;
use std::{
    cell::RefCell,
    ops::{Deref, DerefMut},
    rc::{Rc, Weak},
    sync::Arc,
};

#[cfg(test)]
mod authoring_tests;
#[cfg(test)]
mod tests;

/// Accepted model and the prepared treatment captured by its readers and undo history.
#[derive(Clone, Debug)]
pub(in crate::editor) struct ProjectVersion {
    project: Arc<Project>,
    film_and_paper: Option<Arc<PreparedFilmAndPaper>>,
}

#[derive(Clone, Debug)]
struct PreparedFilmAndPaper {
    model: crate::project::LookModel,
    result: Result<Arc<crate::looks::LookAsset>, Arc<str>>,
}

impl PartialEq for ProjectVersion {
    fn eq(&self, other: &Self) -> bool {
        self.project == other.project
    }
}

impl ProjectVersion {
    pub(in crate::editor) fn snapshot(&self) -> Arc<Project> {
        self.project.clone()
    }

    pub(super) fn with_edits(&self, project: Arc<Project>) -> Self {
        Self {
            project,
            film_and_paper: self.film_and_paper.clone(),
        }
    }

    pub(super) fn record_film_and_paper(
        &mut self,
        result: Result<Arc<crate::looks::LookAsset>, String>,
    ) {
        self.film_and_paper = self.rendering.look.as_ref().map(|record| {
            Arc::new(PreparedFilmAndPaper {
                model: record.model.clone(),
                result: result.map_err(Into::into),
            })
        });
    }

    pub(super) fn set_film_and_paper(
        &mut self,
        choice: Option<(crate::project::Look, Arc<crate::looks::LookAsset>)>,
    ) {
        match choice {
            Some((record, asset)) => {
                self.rendering.look = Some(record);
                self.record_film_and_paper(Ok(asset));
            }
            None => {
                self.rendering.look = None;
                self.film_and_paper = None;
            }
        }
    }

    fn prepared_film_and_paper(&self) -> Option<&PreparedFilmAndPaper> {
        let materials = self.rendering.look.as_ref()?;
        self.film_and_paper
            .as_deref()
            .filter(|prepared| prepared.model == materials.model)
    }

    pub(super) fn film_and_paper_asset(&self) -> Option<Arc<crate::looks::LookAsset>> {
        self.prepared_film_and_paper()?
            .result
            .as_ref()
            .ok()
            .cloned()
    }

    #[cfg(test)]
    pub(super) fn prepared_materials(&self) -> Option<crate::looks::material::Selection> {
        self.prepared_film_and_paper()?.result.as_ref().ok()?;
        self.rendering.look.as_ref()?.resolve().ok()
    }

    pub(super) fn luts(&self) -> crate::looks::LutChain {
        self.rendering.luts(self.film_and_paper_asset())
    }

    pub(super) fn unavailable_film_and_paper(&self) -> Option<&str> {
        self.rendering.look.as_ref()?;
        match self.prepared_film_and_paper() {
            Some(prepared) => prepared.result.as_ref().err().map(AsRef::as_ref),
            None => Some("The selected Film & paper treatment has not been prepared."),
        }
    }
}

impl Default for ProjectVersion {
    fn default() -> Self {
        Project::default().into()
    }
}

impl serde::Serialize for ProjectVersion {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_ref().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for ProjectVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Project::deserialize(deserializer).map(Into::into)
    }
}

impl From<Project> for ProjectVersion {
    fn from(project: Project) -> Self {
        Arc::new(project).into()
    }
}

impl From<Arc<Project>> for ProjectVersion {
    fn from(project: Arc<Project>) -> Self {
        Self {
            project,
            film_and_paper: None,
        }
    }
}

impl Deref for ProjectVersion {
    type Target = Project;
    fn deref(&self) -> &Project {
        &self.project
    }
}

impl DerefMut for ProjectVersion {
    fn deref_mut(&mut self) -> &mut Project {
        Arc::make_mut(&mut self.project)
    }
}

impl AsRef<Project> for ProjectVersion {
    fn as_ref(&self) -> &Project {
        self
    }
}

impl PartialEq<Project> for ProjectVersion {
    fn eq(&self, other: &Project) -> bool {
        self.as_ref() == other
    }
}

impl PartialEq<ProjectVersion> for Project {
    fn eq(&self, other: &ProjectVersion) -> bool {
        self == other.as_ref()
    }
}

/// The scoped owner of a working version. Readers retain data, not editing authority.
pub(in crate::editor) struct Edit<T> {
    values: Rc<RefCell<Arc<T>>>,
    before: Arc<T>,
    label: &'static str,
    photo: Option<crate::project::SourceId>,
}

pub(in crate::editor) struct Preview<T> {
    values: Weak<RefCell<Arc<T>>>,
}

impl<T> Default for Preview<T> {
    fn default() -> Self {
        Self {
            values: Weak::new(),
        }
    }
}

impl<T> Clone for Preview<T> {
    fn clone(&self) -> Self {
        Self {
            values: self.values.clone(),
        }
    }
}

impl<T> Edit<T> {
    pub(in crate::editor) fn from_snapshot(
        values: Arc<T>,
        label: &'static str,
        photo: Option<crate::project::SourceId>,
    ) -> Self {
        Self {
            before: values.clone(),
            values: Rc::new(RefCell::new(values)),
            label,
            photo,
        }
    }

    pub(in crate::editor) fn initial(&self) -> Arc<T> {
        self.before.clone()
    }
    pub(in crate::editor) fn preview(&self) -> Preview<T> {
        Preview {
            values: Rc::downgrade(&self.values),
        }
    }
    pub(super) fn description(&self) -> (&'static str, Option<crate::project::SourceId>) {
        (self.label, self.photo)
    }
    pub(in crate::editor) fn replace_snapshot(&mut self, values: Arc<T>) {
        *self.values.borrow_mut() = values;
    }
    pub(super) fn into_snapshot(self) -> Arc<T> {
        self.values.borrow().clone()
    }

    #[cfg(test)]
    pub(in crate::editor) fn replace(&mut self, values: T) {
        self.replace_snapshot(Arc::new(values));
    }
}

impl<T: Clone> Edit<T> {
    pub(in crate::editor) fn update<R>(&mut self, update: impl FnOnce(&mut T) -> R) -> R {
        update(Arc::make_mut(&mut self.values.borrow_mut()))
    }

    #[cfg(test)]
    pub(in crate::editor) fn values(&self) -> T {
        self.values.borrow().as_ref().clone()
    }
}

impl<T> Preview<T> {
    pub(in crate::editor) fn active(&self) -> bool {
        self.values.strong_count() != 0
    }
    pub(in crate::editor) fn same_edit(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.values, &other.values)
    }
    pub(in crate::editor) fn snapshot(&self) -> Option<Arc<T>> {
        self.values.upgrade().map(|values| values.borrow().clone())
    }
}

pub(in crate::editor) type ProjectEdit = Edit<Project>;
pub(in crate::editor) type DocumentEdit = Edit<Document>;

impl Editor {
    pub(in crate::editor) fn edit_document(
        &mut self,
        label: &'static str,
    ) -> Result<DocumentEdit, Error> {
        if self.editing() {
            return Err(Error::InvalidParameter("finish or cancel the current edit"));
        }
        let edit = Edit::from_snapshot(Arc::new(self.document.capture()), label, None);
        self.document.document_preview = edit.preview();
        Ok(edit)
    }

    pub(in crate::editor) fn owns_document_edit(&self, edit: &DocumentEdit) -> bool {
        self.document.document_preview.same_edit(&edit.preview())
    }

    pub(in crate::editor) fn commit_document(&mut self, edit: DocumentEdit) -> Result<(), Error> {
        if !self.owns_document_edit(&edit) {
            return Err(Error::InvalidParameter("edit scope has retired"));
        }
        let before = self.document.state.project.clone();
        let (label, photo) = edit.description();
        self.document
            .install(Arc::unwrap_or_clone(edit.into_snapshot()));
        self.record_edit(before, label, photo);
        Ok(())
    }

    pub(in crate::editor) fn edit_project(
        &mut self,
        label: &'static str,
    ) -> Result<ProjectEdit, Error> {
        if self.editing() {
            return Err(Error::InvalidParameter("finish or cancel the current edit"));
        }
        let edit = Edit::from_snapshot(self.document.state.project.snapshot(), label, None);
        self.document.project_preview = edit.preview();
        Ok(edit)
    }

    pub(in crate::editor) fn edit_photo(
        &mut self,
        label: &'static str,
    ) -> Result<ProjectEdit, Error> {
        if self.editing() {
            return Err(Error::InvalidParameter("finish or cancel the current edit"));
        }
        let source = self
            .document
            .visit
            .current_source
            .ok_or(Error::InvalidParameter("no photo"))?;
        let edit = Edit::from_snapshot(self.document.state.project.snapshot(), label, Some(source));
        self.document.visit.project_preview = edit.preview();
        Ok(edit)
    }

    pub(in crate::editor) fn commit_project(&mut self, edit: ProjectEdit) -> Result<(), Error> {
        self.commit_project_in_group(edit, None)
    }

    fn commit_project_in_group(
        &mut self,
        edit: ProjectEdit,
        group: Option<egui::Id>,
    ) -> Result<(), Error> {
        let preview = edit.preview();
        let current = if self.document.project_preview.active() {
            &self.document.project_preview
        } else {
            &self.document.visit.project_preview
        };
        if !current.same_edit(&preview) {
            return Err(Error::InvalidParameter("edit scope has retired"));
        }
        let project = preview.snapshot().expect("owned edit");
        if project.as_ref() == self.document.state.project.as_ref() {
            return Ok(());
        }
        let (label, photo) = edit.description();
        let project = self.document.state.project.with_edits(edit.into_snapshot());
        let before = std::mem::replace(&mut self.document.state.project, project);
        self.record_edit_in_group(before, label, photo, group);
        Ok(())
    }
}

impl Editor {
    pub(super) fn photo_settings(&self) -> AdjustmentLayerSettings {
        let project = self.document.project_snapshot();
        let Some(source) = self.document.visit.current_source else {
            return Default::default();
        };
        let adjustment_layers::Target::Layer(layer) = self.adjustment_layer_target() else {
            return Default::default();
        };
        project
            .source(source)
            .ok()
            .and_then(|s| s.adjustment_layers.as_ref())
            .and_then(|layers| layers.layers.iter().find(|record| record.id == layer))
            .map(|record| record.adjustment.photo)
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn photo_settings_mut(&mut self) -> &mut AdjustmentLayerSettings {
        let source = self.document.visit.current_source.expect("selected photo");
        let adjustment_layers::Target::Layer(layer) = self.adjustment_layer_target() else {
            panic!("selected layer")
        };
        &mut self
            .document
            .state
            .project
            .source_mut(source)
            .expect("selected source")
            .adjustment_layers
            .as_mut()
            .expect("selected layer stack")
            .layers
            .iter_mut()
            .find(|record| record.id == layer)
            .expect("selected layer")
            .adjustment
            .photo
    }

    pub(super) fn photo_crop(&self) -> Option<Crop> {
        let project = self.document.project_snapshot();
        self.document
            .visit
            .current_source
            .and_then(|id| project.source(id).ok())
            .and_then(|source| source.crop)
    }

    #[cfg(test)]
    pub(super) fn photo_crop_mut(&mut self) -> &mut Option<Crop> {
        let id = self.document.visit.current_source.expect("selected photo");
        &mut self
            .document
            .state
            .project
            .source_mut(id)
            .expect("selected source")
            .crop
    }

    pub(super) fn photo_orientation(&self) -> Orientation {
        let project = self.document.project_snapshot();
        self.document
            .visit
            .current_source
            .and_then(|id| project.source(id).ok())
            .map(|source| source.orientation)
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn photo_orientation_mut(&mut self) -> &mut Orientation {
        let id = self.document.visit.current_source.expect("selected photo");
        &mut self
            .document
            .state
            .project
            .source_mut(id)
            .expect("selected source")
            .orientation
    }

    pub(super) fn editing(&self) -> bool {
        self.document.document_preview.active()
            || self.document.project_preview.active()
            || self.document.visit.project_preview.active()
    }

    pub(super) fn control_initial(
        &self,
        response: ui::ControlResponse,
        photo: bool,
    ) -> ProjectVersion {
        if response.started {
            return self.document.state.project.clone();
        }
        let photo = photo
            .then_some(self.document.visit.current_source)
            .flatten();
        self.document
            .history
            .control_initial(response.id, photo, &self.document.state.project)
            .unwrap_or_else(|| self.document.state.project.clone())
    }

    pub(super) fn begin_control(
        &mut self,
        response: ui::ControlResponse,
        photo: bool,
    ) -> Option<ProjectEdit> {
        if response.started {
            self.document.history.finish_group();
        }
        if response.cancelled {
            if let Some(initial) = self.document.history.control_initial(
                response.id,
                photo
                    .then_some(self.document.visit.current_source)
                    .flatten(),
                &self.document.state.project,
            ) {
                let edit = if photo {
                    self.edit_photo("Photo settings")
                } else {
                    self.edit_project("Roll settings")
                };
                if let Ok(mut edit) = edit {
                    edit.replace_snapshot(initial.snapshot());
                    self.commit_control(edit, response);
                }
            }
            self.document.history.finish_control(response.id);
            return None;
        }
        if !response.active && !response.changed {
            self.document.history.finish_control(response.id);
        }
        if !response.enabled || !response.changed {
            return None;
        }
        if photo {
            self.edit_photo("Photo settings").ok()
        } else {
            self.edit_project("Roll settings").ok()
        }
    }

    pub(super) fn commit_control(&mut self, edit: ProjectEdit, response: ui::ControlResponse) {
        if let Err(error) = self.commit_project_in_group(edit, Some(response.id)) {
            self.status = format!("Edit rejected: {error}");
        }
        if !response.active {
            self.document.history.finish_control(response.id);
        }
    }
}

impl Editor {
    pub(super) fn edit_photo_geometry(
        &mut self,
        label: &'static str,
        edit: impl FnOnce(&mut Orientation, &mut Option<Crop>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut draft = self.edit_photo(label)?;
        let mut orientation = self.photo_orientation();
        let mut crop = self.photo_crop();
        edit(&mut orientation, &mut crop)?;
        if let Some(candidate) = crop {
            let area = self
                .document
                .visit
                .canvas
                .ready
                .as_ref()
                .map(|ready| ready.area)
                .or_else(|| {
                    let source = self
                        .document
                        .state
                        .project
                        .source(self.document.visit.current_source?)
                        .ok()?;
                    Some(source.active_area.into())
                })
                .ok_or(Error::InvalidParameter(
                    "Photo geometry source is unavailable",
                ))?;
            candidate.region(area)?;
        }
        if orientation == self.photo_orientation() && crop == self.photo_crop() {
            return Ok(());
        }
        let source = self
            .document
            .visit
            .current_source
            .expect("current edit source");
        draft.update(|project| {
            let source = project.source_mut(source).expect("current edit source");
            source.orientation = orientation;
            source.crop = crop;
        });
        self.commit_project(draft)?;
        self.fit_photo_view();
        Ok(())
    }
}
