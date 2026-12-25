//! The layer stack, list and mask interaction for one photographic visit.
use super::{
    Document,
    editing::{
        controls::Control,
        session::{PhotoTarget, Writer},
    },
    status, tool, viewer,
};
use crate::{
    Error,
    adjustment_layers::AdjustmentLayer,
    application::Task,
    project::{AdjustmentLayerId, AdjustmentLayers, Project, SourceId},
};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

mod controls;
mod list;
mod mask;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Target {
    #[default]
    None,
    Layer(AdjustmentLayerId),
}

/// The displayed adjustment and the authority to edit that same layer on this visit.
pub(super) struct SelectedLayer {
    pub photo: SourceId,
    pub id: AdjustmentLayerId,
    pub adjustment: AdjustmentLayer,
    writer: Writer,
    target: PhotoTarget,
}

pub(super) struct Layers {
    stack: Rc<Stack>,
    tools: tool::Tools,
    masks: mask::MaskEditor,
    reorder: list::LayerReorder,
    deletion: Option<Task<()>>,
    selection_lock: Rc<()>,
    control: Control,
}

/// Shared by the inspector and its installed tool. Neither owns the photograph.
struct Stack {
    viewer: viewer::PhotoHandle,
    writer: Writer,
    current: Cell<Option<(SourceId, AdjustmentLayerId)>>,
    rename: RefCell<Option<(SourceId, AdjustmentLayerId, String)>>,
    rename_focus: Cell<bool>,
    reveal: Cell<bool>,
    show_coverage: Cell<bool>,
    mask_blocker: Cell<Option<&'static str>>,
}

/// A picker can hold selection steady without keeping the visit open.
/// The caller resolves the current stack when the pick returns.
pub(super) struct HeldSelection {
    stack: Weak<Stack>,
    _lock: Rc<()>,
}

impl HeldSelection {
    pub(super) fn target(&self) -> Target {
        self.stack
            .upgrade()
            .map_or(Target::None, |stack| stack.target())
    }
}

impl Layers {
    pub(super) fn new(viewer: viewer::PhotoHandle, writer: Writer, tools: tool::Tools) -> Self {
        Self {
            stack: Rc::new(Stack {
                viewer,
                writer,
                current: Cell::default(),
                rename: RefCell::default(),
                rename_focus: Cell::default(),
                reveal: Cell::default(),
                show_coverage: Cell::default(),
                mask_blocker: Cell::default(),
            }),
            tools,
            masks: Default::default(),
            reorder: Default::default(),
            deletion: None,
            selection_lock: Rc::new(()),
            control: Control::default(),
        }
    }

    pub(super) fn reset(&mut self) {
        *self = Self::new(
            self.stack.viewer.clone(),
            self.stack.writer.clone(),
            self.tools.clone(),
        );
    }

    pub(super) fn hold_selection(&self) -> HeldSelection {
        HeldSelection {
            stack: Rc::downgrade(&self.stack),
            _lock: self.selection_lock.clone(),
        }
    }

    pub(super) fn target(&self) -> Target {
        self.stack.target()
    }

    pub(super) fn selected(&self) -> Option<SelectedLayer> {
        let Target::Layer(id) = self.target() else {
            return None;
        };
        let photo = self.stack.id()?;
        let project = self.stack.effective().ok()?;
        let row = project
            .source(photo)
            .ok()?
            .adjustment_layers
            .as_ref()?
            .get(id)?;
        Some(SelectedLayer {
            photo,
            id,
            adjustment: row.adjustment,
            writer: self.stack.writer.clone(),
            target: self.stack.viewer.edit_target(),
        })
    }

    fn select(&mut self, target: Target) {
        if Rc::strong_count(&self.selection_lock) > 1 {
            return;
        }
        if target != self.target() && self.mask_target().map(Target::Layer) != Some(target) {
            self.cancel_mask();
        }
        self.stack.select(target);
    }

    #[cfg(test)]
    pub(super) fn masking(&self) -> bool {
        self.masks.active().is_some()
    }

    pub(super) fn set_mask_blocker(&self, reason: Option<&'static str>) {
        self.stack.mask_blocker.set(reason);
    }

    fn mask_available(&self) -> bool {
        self.tools.is_live()
            && self.stack.id().is_some()
            && self.stack.viewer.area().is_some()
            && self
                .stack
                .accepted()
                .is_ok_and(|document| document.project.input.ready())
    }

    fn begin_mask(
        &mut self,
        kind: mask::Kind,
        id: Option<AdjustmentLayerId>,
        status: &status::Handle,
    ) -> bool {
        self.mask_available() && self.masks.begin(&self.stack, &self.tools, kind, id, status)
    }

    fn mask_target(&self) -> Option<AdjustmentLayerId> {
        self.masks.target()
    }

    fn cancel_mask(&self) {
        self.masks.cancel();
    }

    pub(super) fn show_coverage(&self) -> bool {
        self.stack.show_coverage.get()
    }

    pub(super) fn set_show_coverage(&self, show: bool) {
        self.stack.show_coverage.set(show);
    }
}

impl Stack {
    fn id(&self) -> Option<SourceId> {
        self.viewer.id()
    }

    fn accepted(&self) -> Result<Arc<Document>, Error> {
        self.writer.reader().accepted()
    }

    fn effective(&self) -> Result<Arc<Project>, Error> {
        self.writer.reader().effective()
    }

    fn target(&self) -> Target {
        let source = self.id();
        let Ok(accepted) = self.accepted() else {
            return Target::None;
        };
        let layers = source
            .and_then(|id| accepted.project.source(id).ok())
            .and_then(|source| source.adjustment_layers.as_ref());
        let selected = self
            .current
            .get()
            .filter(|(selected_source, id)| {
                Some(*selected_source) == source
                    && layers.is_some_and(|layers| layers.get(*id).is_some())
            })
            .or_else(|| Some((source?, layers?.records().last()?.id)));
        self.current.set(selected);
        selected.map_or(Target::None, |(_, id)| Target::Layer(id))
    }

    fn select(&self, target: Target) {
        let selected = match target {
            Target::None => None,
            Target::Layer(id) => self.id().map(|photo| (photo, id)),
        };
        self.current.set(selected);
        self.rename.take();
    }

    fn removed(&self) {
        self.rename.take();
        if self.target() == Target::None {
            self.reveal.set(true);
        }
    }

    fn edit<R>(
        &self,
        label: &'static str,
        edit: impl FnOnce(&mut AdjustmentLayers) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let photo = self
            .id()
            .ok_or(Error::InvalidParameter("no selected source"))?;
        let mut draft = self.writer.edit_photo(label, self.viewer.edit_target())?;
        let result = draft.try_update(|project| {
            edit(
                project
                    .source_mut(photo)?
                    .adjustment_layers
                    .get_or_insert_with(Default::default),
            )
        })?;
        self.writer.commit(draft)?;
        Ok(result)
    }
}

#[cfg(test)]
mod standalone;
#[cfg(test)]
mod tests;
