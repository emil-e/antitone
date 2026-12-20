use super::*;
use crate::editor::editing::ControlScope;
use crate::project::{AdjustmentLayerId, AdjustmentLayers};
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

mod controls;
mod list;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Target {
    #[default]
    None,
    Layer(AdjustmentLayerId),
}

#[derive(Default)]
struct Selection {
    current: Cell<Option<(SourceId, AdjustmentLayerId)>>,
}

impl Selection {
    fn target(&self, source: Option<SourceId>, accepted: &Document) -> Target {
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
}

pub(super) struct LayerSelection(Weak<Selection>);

impl LayerSelection {
    pub(super) fn target(&self, photo: SourceId, accepted: &Document) -> Target {
        self.0
            .upgrade()
            .map_or(Target::None, |s| s.target(Some(photo), accepted))
    }
}

#[derive(Default)]
pub(super) struct AdjustmentLayerEditor {
    selected: Rc<Selection>,
    rename: Option<(SourceId, AdjustmentLayerId, String)>,
    reorder: list::LayerReorder,

    pub(super) show_coverage: bool,
    reveal: bool,
    rename_focus: bool,
}

impl AdjustmentLayerEditor {
    pub(super) fn selection(&self) -> LayerSelection {
        LayerSelection(Rc::downgrade(&self.selected))
    }

    #[cfg(test)]
    pub(super) fn selection_only(&self) -> Self {
        Self {
            selected: Rc::new(Selection {
                current: self.selected.current.clone(),
            }),
            ..Default::default()
        }
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn selected_adjustment_layer_settings(&self) -> Option<GradeSettings> {
        let Target::Layer(id) = self.adjustment_layer_target() else {
            return None;
        };
        self.document
            .accepted()
            .project
            .source(self.document.viewer.id()?)
            .ok()?
            .adjustment_layers
            .as_ref()?
            .get(id)
            .map(|record| record.adjustment.grade)
    }

    pub(super) fn adjustment_layer_target(&self) -> Target {
        let source = self.document.viewer.id();
        let accepted = self.document.accepted();
        self.document
            .visit
            .adjustment_layers
            .selected
            .target(source, &accepted)
    }

    pub(super) fn select_adjustment_layer(&mut self, target: Target) {
        if target != self.adjustment_layer_target()
            && self.mask_target().map(Target::Layer) != Some(target)
        {
            self.cancel_mask();
        }
        if self
            .document
            .visit
            .picker
            .display()
            .is_some_and(|display| display.lock_layer_selection)
        {
            return;
        }

        let selected = match target {
            Target::None => None,
            Target::Layer(id) => self
                .document
                .viewer
                .id()
                .filter(|source| {
                    self.document
                        .accepted()
                        .project
                        .source(*source)
                        .is_ok_and(|source| {
                            source
                                .adjustment_layers
                                .as_ref()
                                .is_some_and(|layers| layers.get(id).is_some())
                        })
                })
                .map(|source| (source, id)),
        };
        self.document
            .visit
            .adjustment_layers
            .selected
            .current
            .set(selected);
        self.document.visit.adjustment_layers.rename = None;
    }

    pub(super) fn reveal_adjustment_layers(&mut self) {
        self.inspector_tab = crate::editor::ui::InspectorTab::Photo;
        self.document.visit.adjustment_layers.reveal = true;
    }

    fn adjustment_layer_actions_available(&self) -> bool {
        !self.interaction_blocked() && !self.dialogs.is_open()
    }

    pub(super) fn edit_adjustment_layers(
        &mut self,
        edit: impl FnOnce(&mut AdjustmentLayers) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.edit_adjustment_layers_named("Adjustment layers", edit)
    }

    pub(super) fn edit_adjustment_layers_named(
        &mut self,
        label: &'static str,
        edit: impl FnOnce(&mut AdjustmentLayers) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut draft = self.edit_photo(label)?;
        let id = self
            .document
            .viewer
            .id()
            .ok_or(Error::InvalidParameter("no selected source"))?;
        draft.try_update(|project| {
            edit(
                project
                    .source_mut(id)?
                    .adjustment_layers
                    .get_or_insert_with(Default::default),
            )
        })?;
        self.commit_project(draft)
    }

    pub(super) fn photo_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut crate::adjustment_layers::AdjustmentLayer),
    ) {
        let Some(source) = self.document.viewer.id() else {
            return;
        };
        let Target::Layer(layer) = self.adjustment_layer_target() else {
            return;
        };
        let Some(mut edit) =
            self.begin_control(response, ControlScope::CurrentPhoto("Photo settings"))
        else {
            return;
        };
        if response.changed {
            let result = edit.try_update(|project| -> Result<(), Error> {
                let source = project.source_mut(source)?;
                source
                    .adjustment_layers
                    .as_mut()
                    .ok_or(Error::InvalidParameter("selected layer is unavailable"))?
                    .edit(layer, write)
            });
            if let Err(error) = result {
                self.status.set(format!("Edit rejected: {error}"));
                return;
            }
        }
        self.commit_control(edit, response);
    }

    pub(super) fn adjustment_layer_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) {
        self.layers_section(ui, cx);
        controls::LayerControls::selected(self).grading(self, ui, cx);
    }
}

#[cfg(test)]
mod tests;
