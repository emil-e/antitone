use super::{Editor, Error, SourceId, Target, UiContext, record_mut, ui};
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage, AdjustmentLayerSettings},
    project::{AdjustmentLayerId, AdjustmentLayerRecord},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct OrderKey(pub(super) AdjustmentLayerId);

#[derive(Default)]
pub(super) struct LayerReorder(pub(super) Option<OrderKey>);

impl LayerReorder {
    fn update(&mut self, ctx: &egui::Context, available: bool) {
        if !available || !egui::DragAndDrop::has_payload_of_type::<OrderKey>(ctx) {
            self.cancel(ctx);
        }
    }

    fn cancel(&mut self, ctx: &egui::Context) {
        if self.0.take().is_some() {
            egui::DragAndDrop::take_payload::<OrderKey>(ctx);
            ctx.request_repaint();
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum DropPosition {
    Above(AdjustmentLayerId),
    Below(AdjustmentLayerId),
}

impl DropPosition {
    fn move_layer(
        self,
        layers: &mut crate::project::AdjustmentLayers,
        dragged: AdjustmentLayerId,
    ) -> Result<(), Error> {
        let (target, above) = match self {
            Self::Above(target) => (target, true),
            Self::Below(target) => (target, false),
        };
        let index_of = |id| layers.layers.iter().position(|record| record.id == id);
        let from = index_of(dragged).ok_or(Error::InvalidParameter(
            "dragged adjustment layer no longer exists",
        ))?;
        let target_index = index_of(target).ok_or(Error::InvalidParameter(
            "destination adjustment layer no longer exists",
        ))?;
        let slot = target_index + usize::from(above);
        let to = slot - usize::from(from < slot);
        if from != to {
            let record = layers.layers.remove(from);
            layers.layers.insert(to, record);
        }
        Ok(())
    }
}

pub(super) fn apply_drop(editor: &mut Editor, key: OrderKey, position: DropPosition) {
    if editor.document.visit.adjustment_layers.reorder.0.take() == Some(key)
        && editor.tab == 1
        && editor.adjustment_layer_actions_available()
        && let Err(error) =
            editor.edit_adjustment_layers(|layers| position.move_layer(layers, key.0))
    {
        editor.status = format!("Adjustment edit rejected: {error}");
    }
}

impl Editor {
    pub(super) fn layers_section(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        mask_controls: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let available = self.adjustment_layer_actions_available() && ui.is_enabled();
        self.document
            .visit
            .adjustment_layers
            .reorder
            .update(ui.ctx(), available);
        let source = self.document.visit.current_source;
        let target = self.adjustment_layer_target();
        let project = self.document.project_snapshot();
        let rows = source
            .and_then(|id| project.source(id).ok())
            .and_then(|source| source.adjustment_layers.as_ref())
            .map_or(&[][..], |layers| layers.layers.as_slice());
        let selected = rows.iter().find(|row| target == Target::Layer(row.id));
        let title = selected.map_or_else(|| "Layers".into(), |row| format!("Layers: {}", row.name));

        // Keep list widget identities separate from the photographic controls.
        let expanded = ui
            .push_id("adjustment-layers", |ui| {
                if std::mem::take(&mut self.document.visit.adjustment_layers.reveal) {
                    ui.scroll_to_cursor(Some(egui::Align::Min));
                }
                ui::section_with_lead(
                    ui,
                    "adjustment-layers",
                    &title,
                    ui::SectionHeader {
                        summary: "",
                        changed: false,
                        reset: None,
                        tool: None,
                        default_open: Some(true),
                    },
                    ui::SectionLead::First,
                    |ui| {
                        self.layer_toolbar(ui, selected, available);
                        ui.add_enabled_ui(available, |ui| {
                            if rows.is_empty() {
                                ui.weak("Add a layer to adjust this photo.");
                            }
                            let target = self.adjustment_layer_target();
                            for record in rows.iter().rev() {
                                ui.push_id((source, record.id), |ui| {
                                    self.layer_row(
                                        ui,
                                        cx,
                                        record,
                                        target == Target::Layer(record.id),
                                    );
                                });
                            }
                            mask_controls(self, ui);
                        });
                    },
                )
                .0
                .is_some()
            })
            .inner;
        if !expanded || ui.input(|input| input.pointer.any_released()) {
            self.document
                .visit
                .adjustment_layers
                .reorder
                .cancel(ui.ctx());
        }
    }

    fn layer_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        selected: Option<&AdjustmentLayerRecord>,
        available: bool,
    ) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if selected
                    .is_some_and(|row| row.adjustment.mask != (AdjustmentLayerCoverage::Global {}))
                {
                    let mut show = self.document.visit.adjustment_layers.show_coverage;
                    if ui
                        .add_enabled_ui(available, |ui| {
                            ui::icons::toggle(
                                ui,
                                ui::icons::Icon::Eye,
                                &mut show,
                                "Mask overlay",
                                "Show mask coverage",
                            )
                        })
                        .inner
                        .clicked()
                    {
                        self.focus_layer_list(ui);
                        self.document.visit.adjustment_layers.show_coverage = show;
                    }
                }
                if ui::icons::button(
                    ui,
                    ui::icons::Icon::AddGlobalAdjustmentLayer,
                    available,
                    "Add global",
                    "Add a whole-image adjustment layer",
                )
                .clicked()
                {
                    self.focus_layer_list(ui);
                    self.add_global_layer();
                }

                let gradients = self.tool_start_available() && self.document.project.input.ready();
                if ui::icons::button(
                    ui,
                    ui::icons::Icon::AddRadialGradient,
                    gradients,
                    "Add radial",
                    "Add radial gradient",
                )
                .clicked()
                {
                    self.focus_layer_list(ui);
                    self.begin_radial_mask(None);
                }
                if ui::icons::button(
                    ui,
                    ui::icons::Icon::AddLinearGradient,
                    gradients,
                    "Add linear",
                    "Add linear gradient",
                )
                .clicked()
                {
                    self.focus_layer_list(ui);
                    self.begin_linear_mask(None);
                }
            });
        });
    }

    fn layer_row(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        record: &AdjustmentLayerRecord,
        selected: bool,
    ) {
        let id = record.id;
        if self
            .document
            .visit
            .adjustment_layers
            .rename
            .as_ref()
            .is_some_and(|(source, layer, _)| {
                Some(*source) == self.document.visit.current_source && *layer == id
            })
        {
            self.layer_rename_field(ui);
            return;
        }

        let target = Target::Layer(id);
        let mut enabled = record.adjustment.enabled;
        let edit_name = format!("Edit {}", record.name);
        let editing = self.mask_target() == Some(id);
        let edit = (record.adjustment.mask != (AdjustmentLayerCoverage::Global {})).then(|| {
            ui::ToolButton::tool(
                ui::icons::Icon::Edit,
                &edit_name,
                if editing {
                    "Finish editing mask"
                } else {
                    "Edit mask"
                },
                editing,
            )
            .enabled(editing || self.mask_tool_available())
        });
        let (row, toggle, edit) = ui::draggable_icon_row(
            ui,
            mask_icon(record.adjustment.mask),
            &record.name,
            selected,
            Some(&mut enabled),
            edit,
        );
        let drop_rect = toggle
            .as_ref()
            .map_or(row.rect, |toggle| row.rect.union(toggle.rect));
        self.layer_reorder_row(ui, id, &row, drop_rect);

        if edit.is_some_and(|response| response.clicked()) {
            self.focus_layer_list(ui);
            self.edit_layer_mask(record);
        } else if toggle.is_some_and(|response| response.changed()) {
            self.focus_layer_list(ui);
            self.set_layer_enabled(id, enabled);
        } else if row.double_clicked() {
            self.focus_layer_list(ui);
            self.begin_layer_rename(id);
        } else if row.clicked() {
            self.finish_layer_rename();
            row.request_focus();
            self.select_layer_from_list(target);
            ui.ctx().request_repaint();
        } else if selected
            && self.document.visit.adjustment_layers.reorder.0.is_none()
            && ui::focused_delete(&row, &self.workspace_input)
        {
            self.focus_layer_list(ui);
            self.delete_layer(id, cx);
        }
    }

    fn layer_reorder_row(
        &mut self,
        ui: &mut egui::Ui,
        id: AdjustmentLayerId,
        row: &egui::Response,
        rect: egui::Rect,
    ) {
        let key = OrderKey(id);
        row.dnd_set_drag_payload(key);
        if row.drag_started() {
            self.focus_layer_list(ui);
            self.document.visit.adjustment_layers.reorder.0 = Some(key);
        }

        let destination = ui.interact(rect, row.id.with("drop"), egui::Sense::hover());
        if ui.is_enabled()
            && let Some(payload) = destination.dnd_hover_payload::<OrderKey>()
            && self.document.visit.adjustment_layers.reorder.0 == Some(*payload)
        {
            let below = ui.input(|input| {
                input
                    .pointer
                    .interact_pos()
                    .is_some_and(|point| point.y >= rect.center().y)
            });
            let (position, y) = if below {
                (DropPosition::Below(id), rect.bottom())
            } else {
                (DropPosition::Above(id), rect.top())
            };
            ui.painter().line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                ui.visuals().selection.stroke,
            );
            if let Some(payload) = destination.dnd_release_payload::<OrderKey>() {
                apply_drop(self, *payload, position);
                ui.ctx().request_repaint();
            }
        }
    }

    fn layer_rename_field(&mut self, ui: &mut egui::Ui) {
        let rename_id = ui.make_persistent_id("rename-input");
        // Escape can clear egui focus before widgets run.
        let cancel = ui
            .memory(|memory| memory.has_focus(rename_id) || memory.had_focus_last_frame(rename_id))
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let state = &mut self.document.visit.adjustment_layers;
        let Some((_, _, text)) = &mut state.rename else {
            return;
        };
        let response = ui
            .add_sized(
                [ui.available_width(), ui::CONTROL_HEIGHT],
                egui::TextEdit::singleline(text)
                    .id(rename_id)
                    .hint_text("Adjustment name"),
            )
            .on_hover_text("Enter or focus loss renames; Escape cancels.");
        if std::mem::take(&mut state.rename_focus) {
            response.request_focus();
        }
        if cancel {
            state.rename = None;
            ui.ctx().request_repaint();
        } else if response.lost_focus() {
            self.finish_layer_rename();
            ui.ctx().request_repaint();
        }
    }

    fn focus_layer_list(&mut self, ui: &egui::Ui) {
        self.finish_layer_rename();
        ui::surrender_keyboard_focus(ui.ctx());
        ui.ctx().request_repaint();
    }

    fn layer_list_active(&self) -> bool {
        self.tab == 1 && self.adjustment_layer_actions_available()
    }

    pub(in crate::editor) fn select_layer_from_list(&mut self, target: Target) {
        if self.layer_list_active() && self.document.visit.current_source.is_some() {
            self.select_adjustment_layer(target);
        }
    }

    fn add_global_layer(&mut self) {
        let Some(source) = self.document.visit.current_source else {
            return;
        };
        let above = match self.adjustment_layer_target() {
            Target::Layer(id) => Some(id),
            Target::None => None,
        };
        let result = (|| {
            let id = self
                .document
                .ids
                .layer(self.document.project.source(source)?)?;
            let record = AdjustmentLayerRecord {
                id,
                name: format!("Global {}", id.0),
                adjustment: AdjustmentLayer::global(AdjustmentLayerSettings::default()),
            };
            self.edit_adjustment_layers(|layers| layers.insert_above(above, record))?;
            Ok::<_, Error>(id)
        })();
        match result {
            Ok(id) => self.select_adjustment_layer(Target::Layer(id)),
            Err(error) => self.status = format!("Adjustment edit rejected: {error}"),
        }
    }

    fn edit_layer_mask(&mut self, record: &AdjustmentLayerRecord) {
        if self.mask_target() == Some(record.id) {
            self.finish_mask(false);
            self.status = "Mask editing finished".into();
            return;
        }
        match record.adjustment.mask {
            AdjustmentLayerCoverage::Linear { .. } => self.begin_linear_mask(Some(record.id)),
            AdjustmentLayerCoverage::Radial { .. } => self.begin_radial_mask(Some(record.id)),
            AdjustmentLayerCoverage::Global {} => {
                self.status = "This layer has no editable mask".into()
            }
        }
    }

    pub(super) fn begin_layer_rename(&mut self, id: AdjustmentLayerId) {
        if !self.layer_list_active() {
            return;
        }
        let Some(source) = self.document.visit.current_source else {
            return;
        };
        self.select_layer_from_list(Target::Layer(id));
        let rename = self
            .document
            .project
            .source(source)
            .ok()
            .and_then(|source| source.adjustment_layers.as_ref())
            .and_then(|layers| layers.layers.iter().find(|record| record.id == id))
            .map(|record| (source, id, record.name.clone()));
        self.document.visit.adjustment_layers.rename_focus = rename.is_some();
        self.document.visit.adjustment_layers.rename = rename;
    }

    fn finish_layer_rename(&mut self) {
        let Some((source, id, name)) = self.document.visit.adjustment_layers.rename.clone() else {
            return;
        };
        if !self.layer_list_active() || Some(source) != self.document.visit.current_source {
            return;
        }
        if name.trim().is_empty() {
            self.document.visit.adjustment_layers.rename = None;
        } else {
            self.rename_layer(id, name);
        }
    }

    pub(super) fn rename_layer(&mut self, id: AdjustmentLayerId, name: String) {
        match self.edit_adjustment_layers(|layers| {
            record_mut(layers, id)?.name = name;
            Ok(())
        }) {
            Ok(()) => self.document.visit.adjustment_layers.rename = None,
            Err(error) => self.status = format!("Adjustment edit rejected: {error}"),
        }
    }

    pub(super) fn set_layer_enabled(&mut self, id: AdjustmentLayerId, enabled: bool) {
        if self.layer_list_active()
            && let Err(error) = self.edit_adjustment_layers(|layers| {
                record_mut(layers, id)?.adjustment.enabled = enabled;
                Ok(())
            })
        {
            self.status = format!("Adjustment edit rejected: {error}");
        }
    }

    pub(super) fn delete_layer(&mut self, id: AdjustmentLayerId, cx: &UiContext<'_, Self>) {
        if self.layer_list_active()
            && let Some(source) = self.document.visit.current_source
            && let Err(error) = self.request_adjustment_layer_deletion(source, id, cx)
        {
            self.status = format!("Adjustment edit rejected: {error}");
        }
    }

    fn request_adjustment_layer_deletion(
        &mut self,
        source: SourceId,
        id: AdjustmentLayerId,
        cx: &UiContext<'_, Self>,
    ) -> Result<(), Error> {
        let source = self.document.project.source(source)?.clone();
        let record = source
            .adjustment_layers
            .as_ref()
            .and_then(|layers| layers.layers.iter().find(|record| record.id == id))
            .ok_or(Error::InvalidParameter("unknown adjustment-layer ID"))?;
        let title = format!("Delete {}?", record.name);
        let response = self.dialogs.show(move |context, dialog, escape| {
            ui::DecisionDialog::new(&title,
                "This removes the layer and its coverage. Other layers and the RAW file are unchanged.",
                "Delete layer").destructive().show(context, dialog, escape)
        });
        self.document.visit.interaction_action = cx.spawn(move |cx| async move {
            if response.await != Ok(ui::DialogChoice::Confirm) {
                return;
            }
            cx.update(|editor| {
                if editor.document.visit.current_source != Some(source.id)
                    || editor.document.project.source(source.id).ok() != Some(&source)
                {
                    editor.status = "Adjustment changed; deletion cancelled".into();
                    return;
                }
                match editor.edit_adjustment_layers(|layers| layers.remove(id)) {
                    Ok(()) => {
                        if editor.adjustment_layer_target() == Target::None && editor.tab == 1 {
                            editor.reveal_adjustment_layers();
                        }
                        editor.document.visit.adjustment_layers.rename = None;
                    }
                    Err(error) => editor.status = format!("Adjustment deletion rejected: {error}"),
                }
            });
        });
        Ok(())
    }
}

fn mask_icon(mask: AdjustmentLayerCoverage) -> ui::icons::Icon {
    match mask {
        AdjustmentLayerCoverage::Global {} => ui::icons::Icon::GlobalAdjustmentLayer,
        AdjustmentLayerCoverage::Linear { .. } => ui::icons::Icon::LinearGradient,
        AdjustmentLayerCoverage::Radial { .. } => ui::icons::Icon::RadialGradient,
    }
}
