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

struct Draft<T> {
    base: Arc<T>,
    preview: Option<Arc<T>>,
}

impl<T> Draft<T> {
    fn current(&self) -> &Arc<T> {
        self.preview.as_ref().unwrap_or(&self.base)
    }

    fn current_mut(&mut self) -> &mut Arc<T> {
        self.preview.as_mut().unwrap_or(&mut self.base)
    }
}

/// The scoped owner of a working version. Readers retain data, not editing authority.
pub(in crate::editor) struct Edit<T> {
    values: Rc<RefCell<Draft<T>>>,
    label: &'static str,
    photo: Option<crate::project::SourceId>,
}

pub(in crate::editor) struct Preview<T> {
    values: Weak<RefCell<Draft<T>>>,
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
            values: Rc::new(RefCell::new(Draft {
                base: values,
                preview: None,
            })),
            label,
            photo,
        }
    }

    pub(in crate::editor) fn initial(&self) -> Arc<T> {
        self.values.borrow().base.clone()
    }
    pub(in crate::editor) fn preview(&self) -> Preview<T> {
        Preview {
            values: Rc::downgrade(&self.values),
        }
    }
    pub(super) fn description(&self) -> (&'static str, Option<crate::project::SourceId>) {
        (self.label, self.photo)
    }
    /// Withdraw the last preview without relinquishing this gesture's edit.
    pub(in crate::editor) fn clear_preview(&mut self) {
        self.values.borrow_mut().preview = None;
    }

    fn replace_snapshot(&mut self, values: Arc<T>) {
        self.values.borrow_mut().preview = Some(values);
    }
    pub(super) fn into_snapshot(self) -> Arc<T> {
        self.values.borrow().current().clone()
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
        let mut next = self.values.borrow().current().clone();
        let result = update(Arc::make_mut(&mut next));
        self.replace_snapshot(next);
        result
    }

    pub(in crate::editor) fn values(&self) -> T {
        self.values.borrow().current().as_ref().clone()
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
        self.values
            .upgrade()
            .and_then(|values| values.borrow().preview.clone())
    }
}

pub(in crate::editor) type ProjectEdit = Edit<Project>;
pub(in crate::editor) type DocumentEdit = Edit<Document>;

impl Editor {
    #[cfg(test)]
    pub(in crate::editor) fn edit_document(
        &mut self,
        label: &'static str,
    ) -> Result<DocumentEdit, Error> {
        self.document.editing.edit_document(label)
    }

    #[cfg(test)]
    pub(in crate::editor) fn owns_document_edit(&self, edit: &DocumentEdit) -> bool {
        self.document.editing.owns_document_edit(edit)
    }

    #[cfg(test)]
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

    #[cfg(test)]
    pub(in crate::editor) fn preview_exposure(&self) -> ProjectEdit {
        let mut edit = self.edit_project("Exposure").unwrap();
        edit.update(|project| project.grade.exposure += 0.5)
            .unwrap();
        edit
    }

    #[cfg(test)]
    pub(in crate::editor) fn edit_photo(&self, label: &'static str) -> Result<ProjectEdit, Error> {
        self.document
            .editing
            .edit_photo(label, self.document.view().edit_target())
    }

    pub(in crate::editor) fn commit_project(&self, edit: ProjectEdit) -> Result<(), Error> {
        self.document.editing.writer().commit(edit)
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn photo_settings(&self) -> GradeSettings {
        let project = self.document.project_snapshot();
        let Some(source) = self.document.view().id() else {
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
        let source = self.document.view().id().expect("selected photo");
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

    pub(super) fn selected_photo(&self) -> Option<viewer::SelectedPhoto> {
        self.document.view().handle().selected()
    }

    pub(super) fn photo_crop(&self) -> Option<Crop> {
        self.selected_photo()?.effective_crop
    }

    #[cfg(test)]
    pub(super) fn photo_crop_mut(&mut self) -> std::cell::RefMut<'_, Option<Crop>> {
        let id = self.document.view().id().expect("selected photo");
        std::cell::RefMut::map(self.document.fixture(), |document| {
            &mut document
                .project
                .source_mut(id)
                .expect("selected source")
                .crop
        })
    }

    #[cfg(test)]
    pub(super) fn photo_orientation(&self) -> Orientation {
        self.selected_photo()
            .map(|photo| photo.orientation)
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(super) fn photo_orientation_mut(&mut self) -> std::cell::RefMut<'_, Orientation> {
        let id = self.document.view().id().expect("selected photo");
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
        if edit_photo_geometry(
            &self.document.editing.writer(),
            &self.document.view().handle(),
            label,
            edit,
        )? {
            self.document.view().fit();
        }
        Ok(())
    }
}

pub(super) fn edit_photo_geometry(
    writer: &session::Writer,
    viewer: &viewer::PhotoHandle,
    label: &'static str,
    edit: impl FnOnce(&mut Orientation, &mut Option<Crop>) -> Result<(), Error>,
) -> Result<bool, Error> {
    let photo = viewer
        .selected()
        .ok_or(Error::InvalidParameter("no photo"))?;
    let mut draft = writer.edit_photo(label, viewer.edit_target())?;
    let mut orientation = photo.orientation;
    let mut crop = photo.effective_crop;
    edit(&mut orientation, &mut crop)?;
    if let Some(candidate) = crop {
        let area =
            match &photo.loaded {
                Some(key) => key.development().layout.active_area.into(),
                None => photo.area(writer.reader().accepted()?.as_ref()).ok_or(
                    Error::InvalidParameter("Photo geometry source is unavailable"),
                )?,
            };
        candidate.region(area)?;
    }
    if orientation == photo.orientation && crop == photo.effective_crop {
        return Ok(false);
    }
    draft.try_update(|project| {
        let source = project.source_mut(photo.id)?;
        if orientation != photo.orientation {
            source.orientation = Some(orientation);
        }
        source.crop = crop;
        Ok(())
    })?;
    writer.commit(draft)?;
    Ok(true)
}
