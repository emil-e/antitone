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
pub(super) mod controls;
pub(super) mod session;
pub(super) use controls::ControlScope;
#[cfg(test)]
mod tests;

/// Copy-on-write project state shared by readers and undo history.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::editor) struct ProjectVersion {
    project: Arc<Project>,
}

impl ProjectVersion {
    pub(in crate::editor) fn snapshot(&self) -> Arc<Project> {
        self.project.clone()
    }
}

impl Default for ProjectVersion {
    fn default() -> Self {
        Project::default().into()
    }
}

#[cfg(test)]
impl serde::Serialize for ProjectVersion {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_ref().serialize(serializer)
    }
}

impl From<Project> for ProjectVersion {
    fn from(project: Project) -> Self {
        Arc::new(project).into()
    }
}

impl From<Arc<Project>> for ProjectVersion {
    fn from(project: Arc<Project>) -> Self {
        Self { project }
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
    fn replace_snapshot(&mut self, values: Arc<T>) {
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

impl DocumentEdit {
    pub(in crate::editor) fn replace_document(&mut self, document: Document) {
        self.replace_snapshot(Arc::new(document));
    }
}

#[cfg(test)]
impl<T: Clone> Edit<T> {
    pub(in crate::editor) fn update_fixture<R>(&mut self, update: impl FnOnce(&mut T) -> R) -> R {
        let mut next = self.values.borrow().clone();
        let result = update(Arc::make_mut(&mut next));
        self.replace_snapshot(next);
        result
    }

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
        self.document.editing.edit_document(label)
    }

    pub(in crate::editor) fn owns_document_edit(&self, edit: &DocumentEdit) -> bool {
        self.document.editing.owns_document_edit(edit)
    }

    pub(in crate::editor) fn commit_document(&mut self, edit: DocumentEdit) -> Result<(), Error> {
        self.document.editing.commit_document(edit)?;
        self.document.retain_source_evidence();
        Ok(())
    }

    pub(in crate::editor) fn edit_project(
        &self,
        label: &'static str,
    ) -> Result<ProjectEdit, Error> {
        self.document.editing.writer().edit(label)
    }

    pub(in crate::editor) fn edit_photo(&self, label: &'static str) -> Result<ProjectEdit, Error> {
        let visit = &self.document.visit;
        let photo = visit
            .current_source
            .ok_or(Error::InvalidParameter("no photo"))?;
        self.document
            .editing
            .edit_photo(label, photo, &visit.lifetime)
    }

    pub(in crate::editor) fn commit_project(&self, edit: ProjectEdit) -> Result<(), Error> {
        self.document.editing.writer().commit(edit)
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn photo_settings(&self) -> GradeSettings {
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
            .and_then(|layers| layers.get(layer))
            .map(|record| record.adjustment.grade)
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn set_test_photo_settings(&mut self, edit: impl FnOnce(&mut GradeSettings)) {
        let source = self.document.visit.current_source.expect("selected photo");
        let adjustment_layers::Target::Layer(layer) = self.adjustment_layer_target() else {
            panic!("selected layer")
        };
        self.document
            .fixture()
            .project
            .source_mut(source)
            .expect("selected source")
            .adjustment_layers
            .as_mut()
            .expect("selected layer stack")
            .edit(layer, |layer| edit(&mut layer.grade))
            .expect("usable fixture layer");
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
    pub(super) fn photo_crop_mut(&mut self) -> std::cell::RefMut<'_, Option<Crop>> {
        let id = self.document.visit.current_source.expect("selected photo");
        std::cell::RefMut::map(self.document.fixture(), |document| {
            &mut document
                .project
                .source_mut(id)
                .expect("selected source")
                .crop
        })
    }

    pub(super) fn photo_orientation(&self) -> Orientation {
        let project = self.document.project_snapshot();
        self.document
            .visit
            .current_source
            .and_then(|id| project.source(id).ok())
            .map(|source| self.document.accepted().photo_orientation_for(source))
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn photo_orientation_mut(&mut self) -> std::cell::RefMut<'_, Orientation> {
        let id = self.document.visit.current_source.expect("selected photo");
        let orientation = self.photo_orientation();
        std::cell::RefMut::map(self.document.fixture(), |document| {
            document
                .project
                .source_mut(id)
                .expect("selected source")
                .orientation
                .get_or_insert(orientation)
        })
    }

    pub(super) fn editing(&self) -> bool {
        self.document.editing.busy()
    }
}

impl Editor {
    pub(super) fn edit_photo_geometry(
        &mut self,
        label: &'static str,
        edit: impl FnOnce(&mut Orientation, &mut Option<Crop>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut draft = self.edit_photo(label)?;
        let before_orientation = self.photo_orientation();
        let mut orientation = before_orientation;
        let mut crop = self.photo_crop();
        edit(&mut orientation, &mut crop)?;
        if let Some(candidate) = crop {
            let area = self
                .document
                .visit
                .source
                .ready
                .as_ref()
                .map(|ready| ready.area())
                .or_else(|| self.selected_area())
                .ok_or(Error::InvalidParameter(
                    "Photo geometry source is unavailable",
                ))?;
            candidate.region(area)?;
        }
        if orientation == before_orientation && crop == self.photo_crop() {
            return Ok(());
        }
        let source = self
            .document
            .visit
            .current_source
            .expect("current edit source");
        draft.update(|project| {
            let source = project.source_mut(source).expect("current edit source");
            if orientation != before_orientation {
                source.orientation = Some(orientation);
            }
            source.crop = crop;
        })?;
        self.commit_project(draft)?;
        self.document.visit.viewport.fit();
        Ok(())
    }
}
