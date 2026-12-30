//! A single document's photographic edits. Navigation and tool drafts belong
//! to callers; neither is needed to read a version or to make a change.
mod files;

use super::{DocumentEdit, Preview, ProjectEdit, ProjectVersion};
use crate::{
    Error,
    editor::{
        document::Document,
        history::{Direction, History, Restored},
    },
    image_recipe::ImageRecipe,
    project::{Project, SourceId},
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

pub(in crate::editor) struct Editing(Rc<RefCell<State>>);

struct State {
    accepted: Arc<Document>,
    history: History,
    working: Working,
    saving: std::sync::Weak<()>,
}

/// The source selected by a live owner. Retaining a draft must not keep
/// its target alive or let it publish after the owner has departed.
#[derive(Clone, Default)]
pub(in crate::editor) struct PhotoTarget(Weak<SourceId>);

impl PhotoTarget {
    pub(in crate::editor) fn new(source: &Rc<SourceId>) -> Self {
        Self(Rc::downgrade(source))
    }

    fn id(&self) -> Result<SourceId, Error> {
        self.0.upgrade().map(|id| *id).ok_or(RETIRED_EDIT)
    }

    fn is_live(&self) -> bool {
        self.0.strong_count() != 0
    }
}

#[derive(Default)]
enum Working {
    #[default]
    Idle,
    Document(Preview<Document>),
    Project {
        preview: Preview<Project>,
        target: Option<PhotoTarget>,
    },
}

impl Working {
    fn project(&self) -> Option<&Preview<Project>> {
        match self {
            Self::Project { preview, target }
                if target.as_ref().is_none_or(PhotoTarget::is_live) =>
            {
                Some(preview)
            }
            _ => None,
        }
    }

    fn owns(&self, edit: &ProjectEdit) -> bool {
        self.project().is_some_and(|p| p.same_edit(&edit.preview()))
    }

    fn document(&self) -> Option<&Preview<Document>> {
        match self {
            Self::Document(preview) => Some(preview),
            _ => None,
        }
    }

    fn busy(&self) -> bool {
        self.project().and_then(Preview::snapshot).is_some()
            || self.document().is_some_and(Preview::active)
    }
}

#[derive(Clone)]
pub(in crate::editor) struct Reader(Weak<RefCell<State>>);

#[derive(Clone)]
pub(in crate::editor) struct Writer(Weak<RefCell<State>>);

pub(in crate::editor) struct Import {
    owner: Weak<RefCell<State>>,
    edit: DocumentEdit,
}

/// A save serializes file operations, not photographic edits. The worker
/// and its continuation keep the reservation, neither keeps the session alive.
pub(in crate::editor) struct Save {
    owner: Weak<RefCell<State>>,
    snapshot: Document,
    reservation: Arc<()>,
}

const BUSY: Error = Error::InvalidParameter("finish or cancel the current edit");
const RETIRED_EDIT: Error = Error::InvalidParameter("edit scope has retired");
const RETIRED: Error = Error::InvalidParameter("editing session closed");

impl Editing {
    pub(in crate::editor) fn new(document: Document) -> Result<Self, Error> {
        document.require_registrations()?;
        Ok(Self(Rc::new(RefCell::new(State {
            accepted: Arc::new(document),
            history: History::default(),
            working: Working::Idle,
            saving: Default::default(),
        }))))
    }

    pub(in crate::editor) fn accepted(&self) -> Arc<Document> {
        self.0.borrow().accepted.clone()
    }

    pub(in crate::editor) fn effective(&self) -> ProjectVersion {
        self.0.borrow().effective().into()
    }

    pub(in crate::editor) fn busy(&self) -> bool {
        self.0.borrow().working.busy()
    }

    #[cfg(test)]
    pub(in crate::editor) fn edit_photo(
        &self,
        label: &'static str,
        target: PhotoTarget,
    ) -> Result<ProjectEdit, Error> {
        self.writer().edit_photo(label, target)
    }

    pub(in crate::editor) fn edit_document(
        &self,
        label: &'static str,
    ) -> Result<DocumentEdit, Error> {
        let mut state = self.0.borrow_mut();
        state.available()?;
        state.file_operation_available()?;
        let edit = DocumentEdit::from_snapshot(state.accepted.clone(), label, None);
        state.working = Working::Document(edit.preview());
        Ok(edit)
    }

    #[cfg(test)]
    pub(in crate::editor) fn owns_document_edit(&self, edit: &DocumentEdit) -> bool {
        self.0.borrow().owns_document_edit(edit)
    }

    #[cfg(test)]
    pub(in crate::editor) fn commit_document(&self, edit: DocumentEdit) -> Result<(), Error> {
        self.0.borrow_mut().commit_document(edit)
    }

    pub(in crate::editor) fn begin_import(&self) -> Result<Import, Error> {
        Ok(Import {
            owner: Rc::downgrade(&self.0),
            edit: self.edit_document("Import photos")?,
        })
    }

    pub(in crate::editor) fn begin_save(
        &self,
        metadata: Arc<crate::spatial_metadata::Metadata>,
    ) -> Result<Save, Error> {
        let mut state = self.0.borrow_mut();
        state.available()?;
        state.file_operation_available()?;
        let reservation = Arc::new(());
        state.saving = Arc::downgrade(&reservation);
        let mut snapshot = (*state.accepted).clone();
        snapshot.spatial_metadata = metadata;
        snapshot.freeze_for_save();
        Ok(Save {
            owner: Rc::downgrade(&self.0),
            snapshot,
            reservation,
        })
    }

    pub(in crate::editor) fn reader(&self) -> Reader {
        Reader(Rc::downgrade(&self.0))
    }

    pub(in crate::editor) fn writer(&self) -> Writer {
        Writer(Rc::downgrade(&self.0))
    }

    pub(in crate::editor) fn label(&self, direction: Direction) -> Option<&'static str> {
        self.0.borrow().history.label(direction)
    }

    pub(in crate::editor) fn restore(
        &self,
        direction: Direction,
    ) -> Result<Option<Restored>, Error> {
        let mut state = self.0.borrow_mut();
        state.available()?;
        let mut project = state.accepted.project.clone();
        let restored = state.history.restore(&mut project, direction);
        if restored.is_some() {
            state.working = Working::Idle;
            Arc::make_mut(&mut state.accepted).project = project;
        }
        Ok(restored)
    }
}

impl State {
    fn file_operation_available(&self) -> Result<(), Error> {
        if self.saving.strong_count() != 0 {
            return Err(Error::InvalidParameter("save in progress"));
        }
        Ok(())
    }

    fn owns_document_edit(&self, edit: &DocumentEdit) -> bool {
        self.working
            .document()
            .is_some_and(|p| p.same_edit(&edit.preview()))
    }

    fn commit_document(&mut self, edit: DocumentEdit) -> Result<(), Error> {
        if !self.owns_document_edit(&edit) {
            return Err(RETIRED_EDIT);
        }
        let (label, photo) = edit.description();
        let candidate = edit.into_snapshot();
        self.accepted.require_successor(&candidate)?;
        self.history.record(
            self.accepted.project.clone(),
            candidate.project.clone(),
            label,
            photo,
        );
        self.accepted = candidate;
        Ok(())
    }

    fn accept_written(&mut self, written: Document) {
        if self.accepted.path != written.path {
            self.history.adopt_written_locators(&written);
            // An adjustment begun after capture must not put the old paths
            // back on commit, nor retain stale ones in its live preview.
            if let Some(working) = self.working.project().and_then(|p| p.values.upgrade()) {
                written.adopt_written_locators(Arc::make_mut(working.borrow_mut().current_mut()));
            }
        }
        Arc::make_mut(&mut self.accepted).accept_written(written);
    }

    fn available(&self) -> Result<(), Error> {
        if self.working.busy() {
            return Err(BUSY);
        }
        Ok(())
    }

    fn document(&self) -> Arc<Document> {
        self.working
            .document()
            .and_then(Preview::snapshot)
            .unwrap_or_else(|| self.accepted.clone())
    }

    fn effective(&self) -> Arc<Project> {
        self.working
            .project()
            .and_then(Preview::snapshot)
            .unwrap_or_else(|| self.document().project.snapshot())
    }
}

impl Reader {
    pub(in crate::editor) fn effective_document(&self) -> Result<Arc<Document>, Error> {
        let owner = self.0.upgrade().ok_or(RETIRED)?;
        let state = owner.borrow();
        let mut document = state.document();
        if let Some(project) = state.working.project().and_then(Preview::snapshot) {
            Arc::make_mut(&mut document).project = project.into();
        }
        Ok(document)
    }

    pub(in crate::editor) fn busy(&self) -> bool {
        self.0
            .upgrade()
            .is_none_or(|owner| owner.borrow().working.busy())
    }

    pub(in crate::editor) fn accepted(&self) -> Result<Arc<Document>, Error> {
        Ok(self.0.upgrade().ok_or(RETIRED)?.borrow().accepted.clone())
    }

    pub(in crate::editor) fn effective(&self) -> Result<Arc<Project>, Error> {
        Ok(self.0.upgrade().ok_or(RETIRED)?.borrow().effective())
    }

    pub(in crate::editor) fn photograph(&self, id: SourceId) -> Result<ImageRecipe, Error> {
        let owner = self.0.upgrade().ok_or(RETIRED)?;
        let document = owner.borrow().document();
        let project = self.effective()?;
        document.image_recipe_in(&project, id)
    }
}

impl Writer {
    pub(in crate::editor) fn reader(&self) -> Reader {
        Reader(self.0.clone())
    }

    pub(in crate::editor) fn edit_photo(
        &self,
        label: &'static str,
        target: PhotoTarget,
    ) -> Result<ProjectEdit, Error> {
        self.begin(label, Some(target))
    }

    pub(in crate::editor) fn edit(&self, label: &'static str) -> Result<ProjectEdit, Error> {
        self.begin(label, None)
    }

    /// Acquisition supersedes any project edit. Only a successful update
    /// exposes a preview; holding the right alone does not block commands.
    pub(in crate::editor) fn begin(
        &self,
        label: &'static str,
        target: Option<PhotoTarget>,
    ) -> Result<ProjectEdit, Error> {
        let owner = self.0.upgrade().ok_or(RETIRED)?;
        let mut state = owner.borrow_mut();
        let photo = target.as_ref().map(PhotoTarget::id).transpose()?;
        // Registration owns the whole document, including the source facts.
        if state.working.document().is_some_and(Preview::active) {
            return Err(BUSY);
        }
        let edit = ProjectEdit::from_snapshot(state.accepted.project.snapshot(), label, photo);
        state.working = Working::Project {
            preview: edit.preview(),
            target,
        };
        Ok(edit)
    }

    pub(in crate::editor) fn owns(&self, edit: &ProjectEdit) -> bool {
        self.0
            .upgrade()
            .is_some_and(|owner| owner.borrow().working.owns(edit))
    }

    pub(in crate::editor) fn commit(&self, edit: ProjectEdit) -> Result<(), Error> {
        let owner = self.0.upgrade().ok_or(RETIRED)?;
        let mut state = owner.borrow_mut();
        if !state.working.owns(&edit) {
            return Err(RETIRED_EDIT);
        }
        let (label, photo) = edit.description();
        let candidate = edit.into_snapshot();
        let before = state.accepted.project.clone();

        if *candidate != before {
            state
                .history
                .record(before, candidate.clone().into(), label, photo);
            Arc::make_mut(&mut state.accepted).project = candidate.into();
        }
        Ok(())
    }
}

fn check_sources(current: &Project, candidate: &Project) -> Result<(), Error> {
    // Writers may remove or reorder photos. Only registration can introduce
    // an identity, and only Save As can change the corresponding locator.
    let mut remaining: std::collections::HashMap<_, _> =
        current.sources.iter().map(|s| (s.id, &s.path)).collect();
    for source in &candidate.sources {
        if remaining.remove(&source.id) != Some(&source.path) || source.starting_ev.is_some() {
            return Err(Error::InvalidParameter("invalid photo registration"));
        }
    }
    Ok(())
}

impl ProjectEdit {
    pub(in crate::editor) fn update(
        &mut self,
        change: impl FnOnce(&mut Project),
    ) -> Result<(), Error> {
        self.try_update(|project| {
            change(project);
            Ok(())
        })
    }

    /// Build privately. Reentrant readers see the last successful version.
    pub(in crate::editor) fn try_update<R>(
        &mut self,
        change: impl FnOnce(&mut Project) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut next = self.values.borrow().current().clone();
        let result = change(Arc::make_mut(&mut next))?;
        self.try_replace(next)?;
        Ok(result)
    }

    pub(in crate::editor) fn try_replace(&mut self, candidate: Arc<Project>) -> Result<(), Error> {
        check_sources(self.values.borrow().current(), &candidate)?;
        self.replace_snapshot(candidate);
        Ok(())
    }
}

#[cfg(test)]
impl Editing {
    pub(in crate::editor) fn fixture(&mut self) -> std::cell::RefMut<'_, Document> {
        std::cell::RefMut::map(self.0.borrow_mut(), |s| Arc::make_mut(&mut s.accepted))
    }

    pub(in crate::editor) fn history(&self) -> std::cell::Ref<'_, History> {
        std::cell::Ref::map(self.0.borrow(), |s| &s.history)
    }

    pub(in crate::editor) fn history_mut(&self) -> std::cell::RefMut<'_, History> {
        std::cell::RefMut::map(self.0.borrow_mut(), |s| &mut s.history)
    }

    pub(in crate::editor) fn record_edit(
        &self,
        before: ProjectVersion,
        label: &'static str,
        photo: Option<SourceId>,
    ) {
        let after = self.accepted().project.clone();
        self.history_mut().record(before, after, label, photo);
    }

    pub(in crate::editor) fn project_preview(&self) -> Preview<Project> {
        self.0
            .borrow()
            .working
            .project()
            .cloned()
            .unwrap_or_default()
    }

    pub(in crate::editor) fn retire_edits(&self) {
        self.0.borrow_mut().working = Working::Idle;
    }

    pub(in crate::editor) fn accept_written(&self, saved: Document) {
        self.0.borrow_mut().accept_written(saved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{Redo, Undo};

    #[test]
    fn only_successful_changes_reach_readers_and_only_commit_changes_history() {
        let editing = Editing::new(Document::default()).unwrap();
        let reader = editing.reader();
        let writes = editing.writer();
        let accepted = reader.accepted().unwrap();
        let mut edit = writes.edit("Exposure").unwrap();
        edit.try_update(|project| {
            project.grade.exposure = 0.5;
            assert_eq!(reader.effective()?.grade.exposure, 0.);
            Ok(())
        })
        .unwrap();
        assert!(editing.restore(Undo).is_err());
        let first = reader.effective().unwrap();
        assert_eq!(first.grade.exposure, 0.5);
        assert!(
            edit.try_update(|project| {
                project.grade.exposure = f64::NAN;
                project.grade.validate()?;
                Ok(())
            })
            .is_err()
        );
        assert!(Arc::ptr_eq(&first, &reader.effective().unwrap()));
        edit.try_update(|project| {
            project.grade.exposure = 1.;
            Ok(())
        })
        .unwrap();
        assert_eq!(first.grade.exposure, 0.5);
        assert!(Arc::ptr_eq(&accepted, &reader.accepted().unwrap()));
        assert_eq!(editing.label(Undo), None);
        writes.commit(edit).unwrap();
        assert_eq!(reader.accepted().unwrap().project.grade.exposure, 1.);
        assert_eq!(accepted.project.grade.exposure, 0.);
        assert_eq!(editing.label(Undo), Some("Exposure"));
        assert!(editing.restore(Undo).unwrap().is_some());
        assert!(editing.restore(Undo).unwrap().is_none());
        assert_eq!(reader.effective().unwrap().grade.exposure, 0.);
        let mut cancelled = writes.edit("Cancel").unwrap();
        cancelled
            .try_update(|project| {
                project.grade.exposure = 2.;
                Ok(())
            })
            .unwrap();
        let abandoned = reader.effective().unwrap();
        assert!(editing.restore(Redo).is_err());
        drop(cancelled);
        assert_eq!(abandoned.grade.exposure, 2.);
        assert_eq!(reader.effective().unwrap().grade.exposure, 0.);
        writes.commit(writes.edit("Unchanged").unwrap()).unwrap();
        assert!(editing.restore(Redo).unwrap().is_some());
        assert_eq!(reader.effective().unwrap().grade.exposure, 1.);
    }

    #[test]
    fn replaced_edits_cannot_publish_even_if_the_successor_is_abandoned_or_undone() {
        let editing = Editing::new(Document::default()).unwrap();
        let writer = editing.writer();
        let original = editing.accepted();

        let mut first = writer.edit("Measurement").unwrap();
        assert_eq!(editing.effective(), original.project);
        assert!(!editing.busy());
        let newer = writer.edit("Control").unwrap();
        drop(newer);
        first.update(|project| project.grade.exposure = 1.).unwrap();
        assert!(writer.commit(first).is_err());
        assert_eq!(editing.accepted().project, original.project);
        assert_eq!(editing.label(Undo), None);

        let mut adjustment = writer.edit("Adjustment").unwrap();
        adjustment
            .update(|project| project.grade.exposure = 2.)
            .unwrap();
        writer.commit(adjustment).unwrap();
        let mut late = writer.edit("Late measurement").unwrap();
        editing.restore(Undo).unwrap().unwrap();
        late.update(|project| project.grade.exposure = 3.).unwrap();
        assert!(writer.commit(late).is_err());
        assert_eq!(editing.accepted().project, original.project);
        assert_eq!(editing.label(Redo), Some("Adjustment"));
    }

    #[test]
    fn neither_handles_nor_pending_edits_keep_the_document_open() {
        let editing = Editing::new(Document::default()).unwrap();
        let reader = editing.reader();
        let writer = editing.writer();
        let edit = writer.edit("Old document").unwrap();
        let snapshot = reader.accepted().unwrap();
        drop(editing);
        assert!(reader.accepted().is_err());
        assert!(reader.effective().is_err());
        assert!(writer.edit("Late").is_err());
        assert!(writer.commit(edit).is_err());
        assert_eq!(Arc::strong_count(&snapshot), 1);
    }
}
