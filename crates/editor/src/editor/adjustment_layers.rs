use super::*;
use crate::project::{AdjustmentLayerId, AdjustmentLayers};
use std::cell::Cell;

mod controls;
mod list;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Target {
    #[default]
    None,
    Layer(AdjustmentLayerId),
}

#[derive(Default)]
pub(super) struct AdjustmentLayerEditor {
    selected: Cell<Option<(SourceId, AdjustmentLayerId)>>,
    rename: Option<(SourceId, AdjustmentLayerId, String)>,
    reorder: list::LayerReorder,

    pub(super) show_coverage: bool,
    reveal: bool,
    rename_focus: bool,
}

impl AdjustmentLayerEditor {
    pub(super) fn selection_only(&self) -> Self {
        Self {
            selected: Cell::new(self.selected.get()),
            ..Default::default()
        }
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn selected_adjustment_layer_settings(&self) -> Option<AdjustmentLayerSettings> {
        let Target::Layer(id) = self.adjustment_layer_target() else {
            return None;
        };
        self.document
            .state
            .project
            .source(self.document.visit.current_source?)
            .ok()?
            .adjustment_layers
            .as_ref()?
            .layers
            .iter()
            .find(|record| record.id == id)
            .map(|record| record.adjustment.photo)
    }

    pub(super) fn overlay_adjustment_layer_settings(
        &self,
        source: &mut Source,
        photo: AdjustmentLayerSettings,
    ) {
        if self.document.visit.current_source == Some(source.id)
            && let Target::Layer(id) = self.adjustment_layer_target()
            && let Some(record) = source
                .adjustment_layers
                .as_mut()
                .and_then(|layers| layers.layers.iter_mut().find(|record| record.id == id))
        {
            let project = self.document.project_snapshot();
            if self.editing()
                && let Ok(source) = project.source(source.id)
                && let Some(draft) = source
                    .adjustment_layers
                    .as_ref()
                    .and_then(|layers| layers.layers.iter().find(|record| record.id == id))
            {
                record.adjustment = draft.adjustment;
            }
            record.adjustment.photo = photo;
        }
    }

    pub(super) fn adjustment_layer_snapshot(
        &self,
        source: &Source,
        photo: AdjustmentLayerSettings,
    ) -> Result<AdjustmentLayerSnapshot, Error> {
        let mut candidate = source.clone();
        self.overlay_adjustment_layer_settings(&mut candidate, photo);
        candidate.grade_snapshot()
    }

    pub(super) fn adjustment_layer_target(&self) -> Target {
        let source = self.document.visit.current_source;
        let layers = source
            .and_then(|id| self.document.state.project.source(id).ok())
            .and_then(|source| source.adjustment_layers.as_ref());
        let selection = &self.document.visit.adjustment_layers.selected;
        let selected = selection
            .get()
            .filter(|(selected_source, id)| {
                Some(*selected_source) == source
                    && layers
                        .is_some_and(|layers| layers.layers.iter().any(|record| record.id == *id))
            })
            .or_else(|| Some((source?, layers?.layers.last()?.id)));
        selection.set(selected);
        selected.map_or(Target::None, |(_, id)| Target::Layer(id))
    }

    pub(super) fn select_adjustment_layer(&mut self, target: Target) {
        if target != self.adjustment_layer_target()
            && self.mask_target().map(Target::Layer) != Some(target)
        {
            self.finish_mask(false);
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
                .visit
                .current_source
                .filter(|source| {
                    self.document
                        .state
                        .project
                        .source(*source)
                        .is_ok_and(|source| {
                            source.adjustment_layers.as_ref().is_some_and(|layers| {
                                layers.layers.iter().any(|record| record.id == id)
                            })
                        })
                })
                .map(|source| (source, id)),
        };
        self.document.visit.adjustment_layers.selected.set(selected);
        self.document.visit.adjustment_layers.rename = None;
    }

    pub(super) fn reveal_adjustment_layers(&mut self) {
        self.tab = 1;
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
            .visit
            .current_source
            .ok_or(Error::InvalidParameter("no selected source"))?;
        let source = self.document.state.project.source(id)?;
        let mut candidate = source.clone();
        self.overlay_adjustment_layer_settings(&mut candidate, self.photo_settings());
        edit(
            candidate
                .adjustment_layers
                .get_or_insert_with(Default::default),
        )?;
        candidate.grade_snapshot()?;
        draft.update(|project| {
            project
                .source_mut(id)
                .expect("current edit source")
                .adjustment_layers = candidate.adjustment_layers;
        });
        self.commit_project(draft)
    }

    pub(super) fn photo_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut crate::adjustment_layers::AdjustmentLayer),
    ) {
        let Some(source) = self.document.visit.current_source else {
            return;
        };
        let Target::Layer(layer) = self.adjustment_layer_target() else {
            return;
        };
        let Some(mut edit) = self.begin_control(response, true) else {
            return;
        };
        if response.changed {
            let result = edit.update(|project| -> Result<(), Error> {
                let source = project.source_mut(source)?;
                let record = source
                    .adjustment_layers
                    .as_mut()
                    .and_then(|layers| layers.layers.iter_mut().find(|record| record.id == layer))
                    .ok_or(Error::InvalidParameter("selected layer is unavailable"))?;
                write(&mut record.adjustment);
                record.adjustment.validate().map(|_| ())
            });
            if let Err(error) = result {
                self.status = format!("Edit rejected: {error}");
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
        self.layers_section(ui, cx, |editor, ui| {
            controls::LayerControls::selected(editor).mask(editor, ui);
        });
        controls::LayerControls::selected(self).grading(self, ui, cx);
    }
}

fn record_mut(
    layers: &mut AdjustmentLayers,
    id: AdjustmentLayerId,
) -> Result<&mut crate::project::AdjustmentLayerRecord, Error> {
    layers
        .layers
        .iter_mut()
        .find(|record| record.id == id)
        .ok_or(Error::InvalidParameter("unknown adjustment-layer ID"))
}
#[cfg(test)]
mod tests;
