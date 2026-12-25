use super::{Layers, Target, mask::Kind};
use crate::{
    Error,
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    editor::{
        context::Context, editing::controls::Control, status, ui, workspace_input::WorkspaceInput,
    },
    project::{AdjustmentLayerId, AdjustmentLayerRecord, AdjustmentLayers, SourceId},
};

const EDIT_LABEL: &str = "Adjustment layers";

fn layer_label(record: &AdjustmentLayerRecord) -> &str {
    if record.name.trim().is_empty() {
        "Unnamed layer"
    } else {
        &record.name
    }
}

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
        layers: &mut AdjustmentLayers,
        dragged: AdjustmentLayerId,
    ) -> Result<(), Error> {
        let (target, above) = match self {
            Self::Above(target) => (target, true),
            Self::Below(target) => (target, false),
        };
        layers.move_relative(dragged, target, above)
    }
}

#[derive(Clone, Copy)]
enum AddLayer {
    Global,
    Linear,
    Radial,
}

impl Layers {
    pub(super) fn list_available(&self, input: &WorkspaceInput) -> bool {
        self.stack.id().is_some() && !input.is_blocked()
    }

    /// Returns whether a mask tool was installed in this pass.
    pub(in crate::editor) fn show(
        &mut self,
        ui: &mut egui::Ui,
        cx: &Context<'_>,
        input: &WorkspaceInput,
        control: &mut Control,
    ) -> bool {
        let source = self.stack.id();
        let available = self.list_available(input) && ui.is_enabled();
        self.reorder.update(ui.ctx(), available);
        let Ok(project) = self.stack.effective() else {
            return false;
        };
        let target = self.stack.target();
        let rows = source
            .and_then(|id| project.source(id).ok())
            .and_then(|source| source.adjustment_layers.as_ref())
            .map_or(&[][..], AdjustmentLayers::records);
        let selected = rows.iter().find(|row| target == Target::Layer(row.id));
        let title = selected.map_or_else(
            || "Layers".into(),
            |row| format!("Layers: {}", layer_label(row)),
        );

        let gradients = available && self.mask_available();
        let tools = [
            (
                ui::SectionTool {
                    icon: ui::Icon::AddGlobalAdjustmentLayer,
                    enabled: available,
                    name: "Add global",
                    help: "Add a whole-image adjustment layer",
                },
                AddLayer::Global,
            ),
            (
                ui::SectionTool {
                    icon: ui::Icon::AddLinearGradient,
                    enabled: gradients,
                    name: "Add linear",
                    help: "Add linear gradient",
                },
                AddLayer::Linear,
            ),
            (
                ui::SectionTool {
                    icon: ui::Icon::AddRadialGradient,
                    enabled: gradients,
                    name: "Add radial",
                    help: "Add radial gradient",
                },
                AddLayer::Radial,
            ),
        ];

        // Keep list widget identities separate from the photographic controls.
        let mut installed = false;
        let (body, action) = ui
            .push_id("adjustment-layers", |ui| {
                if self.stack.reveal.take() {
                    ui.scroll_to_cursor(Some(egui::Align::Min));
                }
                ui::section_with_trailing_tools(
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
                    &tools,
                    |body| {
                        body.controls(|ui| {
                            ui.add_enabled_ui(available, |ui| {
                                if rows.is_empty() {
                                    ui.weak("Add a layer to adjust this photo.");
                                }

                                for record in rows.iter().rev() {
                                    ui.push_id((source, record.id), |ui| {
                                        installed |= self.layer_row(
                                            ui,
                                            cx,
                                            input,
                                            record,
                                            target == Target::Layer(record.id),
                                        );
                                    });
                                }
                            });
                        });
                        self.mask_controls(control, body, available, cx);
                    },
                )
            })
            .inner;

        if let Some(add) = action.trailing_tool {
            self.focus_layer_list(ui, cx);
            let status = cx.status_handle();
            match add {
                AddLayer::Global => {
                    if let Err(error) = self.add_global_layer() {
                        status.set(format!("Adjustment edit rejected: {error}"));
                    }
                }
                AddLayer::Linear => installed |= self.begin_mask(Kind::Linear, None, &status),
                AddLayer::Radial => installed |= self.begin_mask(Kind::Radial, None, &status),
            }
        }
        if body.is_none() || ui.input(|input| input.pointer.any_released()) {
            self.reorder.cancel(ui.ctx());
        }
        installed
    }

    fn layer_row(
        &mut self,
        ui: &mut egui::Ui,
        cx: &Context<'_>,
        input: &WorkspaceInput,
        record: &AdjustmentLayerRecord,
        selected: bool,
    ) -> bool {
        let id = record.id;
        let source = self.stack.id();
        let renaming = self
            .stack
            .rename
            .borrow()
            .as_ref()
            .is_some_and(|(photo, layer, _)| Some(*photo) == source && *layer == id);
        if renaming {
            self.layer_rename_field(ui, cx);
            return false;
        }

        let target = Target::Layer(id);
        let mut enabled = record.adjustment.enabled;
        let edit_name = format!("Edit {}", layer_label(record));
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
            .enabled(editing || self.mask_available())
        });
        let (row, toggle, edit) = ui::draggable_icon_row(
            ui,
            mask_icon(record.adjustment.mask),
            layer_label(record),
            selected,
            Some(&mut enabled),
            edit,
        );
        let drop_rect = toggle
            .as_ref()
            .map_or(row.rect, |toggle| row.rect.union(toggle.rect));
        self.layer_reorder_row(ui, id, &row, drop_rect, cx);

        if edit.is_some_and(|response| response.clicked()) {
            self.focus_layer_list(ui, cx);
            return self.edit_layer_mask(record, &cx.status_handle());
        } else if toggle.is_some_and(|response| response.changed()) {
            self.focus_layer_list(ui, cx);
            self.set_layer_enabled(id, enabled, &cx.status_handle());
        } else if row.double_clicked() {
            self.focus_layer_list(ui, cx);
            self.begin_layer_rename(id);
        } else if row.clicked() {
            self.finish_layer_rename(cx);
            row.request_focus();
            self.select(target);
            ui.ctx().request_repaint();
        } else if selected && self.reorder.0.is_none() && ui::focused_delete(&row, input) {
            self.focus_layer_list(ui, cx);
            self.delete_layer(id, cx);
        }
        false
    }

    fn layer_reorder_row(
        &mut self,
        ui: &mut egui::Ui,
        id: AdjustmentLayerId,
        row: &egui::Response,
        rect: egui::Rect,
        cx: &Context<'_>,
    ) {
        let key = OrderKey(id);
        row.dnd_set_drag_payload(key);
        if row.drag_started() {
            self.focus_layer_list(ui, cx);
            self.reorder.0 = Some(key);
        }

        let destination = ui.interact(rect, row.id.with("drop"), egui::Sense::hover());
        if ui.is_enabled()
            && let Some(payload) = destination.dnd_hover_payload::<OrderKey>()
            && self.reorder.0 == Some(*payload)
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
                self.apply_drop(*payload, position, &cx.status_handle());
                ui.ctx().request_repaint();
            }
        }
    }

    pub(super) fn apply_drop(
        &mut self,
        key: OrderKey,
        position: DropPosition,
        status: &status::Handle,
    ) {
        if self.reorder.0.take() == Some(key)
            && let Err(error) = self
                .stack
                .edit(EDIT_LABEL, |layers| position.move_layer(layers, key.0))
        {
            status.set(format!("Adjustment edit rejected: {error}"));
        }
    }

    fn layer_rename_field(&mut self, ui: &mut egui::Ui, cx: &Context<'_>) {
        let rename_id = ui.make_persistent_id("rename-input");
        // Escape can clear egui focus before widgets run.
        let cancel = ui
            .memory(|memory| memory.has_focus(rename_id) || memory.had_focus_last_frame(rename_id))
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let Some((source, id, mut text)) = self.stack.rename.take() else {
            return;
        };
        let response = ui
            .add_sized(
                [ui.available_width(), ui::INSPECTOR_ROW_HEIGHT],
                egui::TextEdit::singleline(&mut text)
                    .id(rename_id)
                    .hint_text("Adjustment name"),
            )
            .on_hover_text("Enter or focus loss renames; Escape cancels.");
        if self.stack.rename_focus.take() {
            response.request_focus();
        }
        if cancel {
            ui.ctx().request_repaint();
            return;
        }
        self.stack.rename.replace(Some((source, id, text)));
        if response.lost_focus() {
            self.finish_layer_rename(cx);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn focus_layer_list(&mut self, ui: &egui::Ui, cx: &Context<'_>) {
        self.finish_layer_rename(cx);
        ui::surrender_keyboard_focus(ui.ctx());
        ui.ctx().request_repaint();
    }

    fn add_global_layer(&mut self) -> Result<(), Error> {
        let source = self
            .stack
            .id()
            .ok_or(Error::InvalidParameter("no selected source"))?;
        let document = self.stack.accepted()?;
        let id = document.ids.layer(document.project.source(source)?)?;
        let record = AdjustmentLayerRecord {
            id,
            name: format!("Global {}", id.0),
            adjustment: AdjustmentLayer::global(Default::default()),
        };
        let above = match self.stack.target() {
            Target::Layer(id) => Some(id),
            Target::None => None,
        };
        self.stack
            .edit(EDIT_LABEL, |layers| layers.insert_above(above, record))?;
        self.select(Target::Layer(id));
        Ok(())
    }

    fn edit_layer_mask(&mut self, record: &AdjustmentLayerRecord, status: &status::Handle) -> bool {
        if self.mask_target() == Some(record.id) {
            self.cancel_mask();
            status.set("Mask editing finished");
            return false;
        }
        let kind = match record.adjustment.mask {
            AdjustmentLayerCoverage::Linear { .. } => Kind::Linear,
            AdjustmentLayerCoverage::Radial { .. } => Kind::Radial,
            AdjustmentLayerCoverage::Global {} => return false,
        };
        self.begin_mask(kind, Some(record.id), status)
    }

    pub(super) fn begin_layer_rename(&mut self, id: AdjustmentLayerId) {
        let Some(source) = self.stack.id() else {
            return;
        };
        self.select(Target::Layer(id));
        let rename = self.stack.accepted().ok().and_then(|document| {
            let layers = document
                .project
                .source(source)
                .ok()?
                .adjustment_layers
                .as_ref()?;
            Some((source, id, layers.get(id)?.name.clone()))
        });
        self.stack.rename_focus.set(rename.is_some());
        self.stack.rename.replace(rename);
    }

    fn finish_layer_rename(&mut self, cx: &Context<'_>) {
        let Some((source, id, name)) = self.stack.rename.borrow().clone() else {
            return;
        };
        if cx.input_available() && Some(source) == self.stack.id() {
            self.rename_layer(id, name, &cx.status_handle());
        }
    }

    pub(super) fn rename_layer(
        &mut self,
        id: AdjustmentLayerId,
        name: String,
        status: &status::Handle,
    ) {
        match self
            .stack
            .edit(EDIT_LABEL, |layers| layers.rename(id, name))
        {
            Ok(()) => {
                self.stack.rename.take();
            }
            Err(error) => status.set(format!("Adjustment edit rejected: {error}")),
        }
    }

    pub(super) fn set_layer_enabled(
        &mut self,
        id: AdjustmentLayerId,
        enabled: bool,
        status: &status::Handle,
    ) {
        if let Err(error) = self.stack.edit(EDIT_LABEL, |layers| {
            layers.edit(id, |layer| layer.enabled = enabled)
        }) {
            status.set(format!("Adjustment edit rejected: {error}"));
        }
    }

    pub(super) fn delete_layer(&mut self, id: AdjustmentLayerId, cx: &Context<'_>) {
        if let Some(source) = self.stack.id()
            && let Err(error) = self.request_adjustment_layer_deletion(source, id, cx)
        {
            cx.status(format!("Adjustment edit rejected: {error}"));
        }
    }

    fn request_adjustment_layer_deletion(
        &mut self,
        source: SourceId,
        id: AdjustmentLayerId,
        cx: &Context<'_>,
    ) -> Result<(), Error> {
        let source = self.stack.accepted()?.project.source(source)?.clone();
        let record = source
            .adjustment_layers
            .as_ref()
            .and_then(|layers| layers.get(id))
            .ok_or(Error::InvalidParameter("unknown adjustment-layer ID"))?;
        let title = format!("Delete {}?", layer_label(record));
        let response = cx.dialog(move |context, dialog, escape| {
            ui::DecisionDialog::new(
                &title,
                "This removes the layer and its coverage. Other layers and the RAW file are unchanged.",
                "Delete layer",
            )
            .destructive()
            .show(context, dialog, escape)
        });
        let stack = std::rc::Rc::downgrade(&self.stack);
        self.deletion = cx.spawn(async move |cx| {
            if response.await != Ok(ui::DialogChoice::Confirm) {
                return;
            }
            let Some(stack) = stack.upgrade() else { return };
            if stack.id() != Some(source.id)
                || !stack
                    .accepted()
                    .is_ok_and(|document| document.project.source(source.id).ok() == Some(&source))
            {
                cx.status("Adjustment changed; deletion cancelled");
                return;
            }
            match stack.edit(EDIT_LABEL, |layers| layers.remove(id)) {
                Ok(()) => {
                    stack.removed();
                    cx.request_repaint();
                }
                Err(error) => cx.status(format!("Adjustment deletion rejected: {error}")),
            }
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
