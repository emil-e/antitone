use super::*;
use crate::project::{AdjustmentLayerId, AdjustmentLayers};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Target {
    #[default]
    None,
    Layer(AdjustmentLayerId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct OrderKey(AdjustmentLayerId);

#[derive(Default)]
struct LayerReorder(Option<OrderKey>);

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
enum DropPosition {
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

fn apply_drop(editor: &mut Editor, key: OrderKey, position: DropPosition) {
    if editor.document.visit.adjustment_layers.reorder.0.take() == Some(key)
        && editor.tab == 1
        && editor.adjustment_layer_actions_available()
        && let Err(error) =
            editor.edit_adjustment_layers(|layers| position.move_layer(layers, key.0))
    {
        editor.status = format!("Adjustment edit rejected: {error}");
    }
}

#[derive(Default)]
pub(super) struct AdjustmentLayerEditor {
    selected: Cell<Option<(SourceId, AdjustmentLayerId)>>,
    rename: Option<(SourceId, AdjustmentLayerId, String)>,
    reorder: LayerReorder,

    pub(super) show_coverage: bool,
    panel_collapsed: bool,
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

pub(super) enum Action {
    Select(Target),
    Overlay(bool),
    Edit(AdjustmentLayerId),
    Enable(AdjustmentLayerId, bool),
    RenameStart(AdjustmentLayerId),
    RenameCancel,
    Rename(AdjustmentLayerId, String),
    Delete(AdjustmentLayerId),
    CreateGlobal,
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

    pub(super) fn apply_adjustment_layer_action(
        &mut self,
        action: Action,
        cx: &UiContext<'_, Self>,
    ) {
        if !self.adjustment_layer_actions_available() || self.tab != 1 {
            return;
        }
        let Some(source) = self.document.visit.current_source else {
            return;
        };
        let result = match action {
            Action::CreateGlobal => {
                let above = match self.adjustment_layer_target() {
                    Target::Layer(id) => Some(id),
                    Target::None => None,
                };
                (|| {
                    let id = self
                        .document
                        .ids
                        .layer(self.document.project.source(source)?)?;
                    self.edit_adjustment_layers(|layers| {
                        layers.insert_above(
                            above,
                            crate::project::AdjustmentLayerRecord {
                                id,
                                name: format!("Global {}", id.0),
                                adjustment: crate::adjustment_layers::AdjustmentLayer::global(
                                    AdjustmentLayerSettings::default(),
                                ),
                            },
                        )
                    })?;
                    self.select_adjustment_layer(Target::Layer(id));
                    Ok(())
                })()
            }
            Action::Edit(id) => {
                if self.mask_target() == Some(id) {
                    self.finish_mask(false);
                    self.status = "Mask editing finished".into();
                    return;
                }
                let mask = self
                    .document
                    .project
                    .source(source)
                    .ok()
                    .and_then(|source| source.adjustment_layers.as_ref())
                    .and_then(|layers| layers.layers.iter().find(|layer| layer.id == id))
                    .map(|layer| layer.adjustment.mask);
                match mask {
                    Some(crate::adjustment_layers::AdjustmentLayerCoverage::Linear { .. }) => {
                        self.begin_linear_mask(Some(id))
                    }
                    Some(crate::adjustment_layers::AdjustmentLayerCoverage::Radial { .. }) => {
                        self.begin_radial_mask(Some(id))
                    }
                    _ => self.status = "This layer has no editable mask".into(),
                }
                Ok(())
            }
            Action::Select(target) => {
                self.select_adjustment_layer(target);
                Ok(())
            }
            Action::Overlay(show) => {
                self.document.visit.adjustment_layers.show_coverage = show;
                Ok(())
            }
            Action::RenameStart(id) => {
                self.select_adjustment_layer(Target::Layer(id));
                self.document.visit.adjustment_layers.rename_focus = true;
                self.document.visit.adjustment_layers.rename = self
                    .document
                    .project
                    .source(source)
                    .ok()
                    .and_then(|source| source.adjustment_layers.as_ref())
                    .and_then(|layers| layers.layers.iter().find(|record| record.id == id))
                    .map(|record| (source, id, record.name.clone()));
                Ok(())
            }
            Action::RenameCancel => {
                self.document.visit.adjustment_layers.rename = None;
                Ok(())
            }
            Action::Delete(id) => self.request_adjustment_layer_deletion(source, id, cx),
            Action::Enable(id, enabled) => self.edit_adjustment_layers(|layers| {
                record_mut(layers, id)?.adjustment.enabled = enabled;
                Ok(())
            }),
            Action::Rename(id, name) => {
                let result = self.edit_adjustment_layers(|layers| {
                    record_mut(layers, id)?.name = name;
                    Ok(())
                });
                if result.is_ok() {
                    self.document.visit.adjustment_layers.rename = None;
                }
                result
            }
        };
        if let Err(error) = result {
            self.status = format!("Adjustment edit rejected: {error}");
        }
    }

    pub(super) fn photo_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut crate::adjustment_layers::AdjustmentLayer),
    ) {
        let Some(source) = self.document.visit.current_source else {
            return;
        };
        let adjustment_layers::Target::Layer(layer) = self.adjustment_layer_target() else {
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

    fn photographic_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        mut photo: AdjustmentLayerSettings,
        editable: bool,
        can_pick: bool,
    ) {
        ui.add_enabled_ui(editable, |ui| {
            let (_, action) = ui::section(
                ui,
                "photo-exposure",
                "Exposure",
                ui::SectionHeader {
                    summary: &format!("{:+.2} EV", photo.exposure),
                    changed: photo.exposure != 0.,
                    reset: Some(photo.exposure != 0.),
                    tool: None,
                    default_open: Some(true),
                },
                |ui| {
                    let response = ui::ParameterRow::new(
                        "exposure",
                        "Exposure",
                        -crate::processing::MAX_EXPOSURE..=crate::processing::MAX_EXPOSURE,
                    )
                    .default_value(0.)
                    .slider_range(-3.0..=3.0)
                    .step(0.05)
                    .speed(0.01)
                    .unit("EV")
                    .slider_help(
                        "Slider: ±3 EV; type a value for up to ±16 EV. Shift-drag for finer steps.",
                    )
                    .show(ui, &mut photo.exposure)
                    .edit;
                    self.photo_control(response, |adjustment| {
                        adjustment.photo.exposure = photo.exposure
                    });
                },
            );
            if action.reset {
                self.photo_control(
                    ui::ControlResponse::action(
                        ui.make_persistent_id("reset-photo-exposure"),
                        true,
                    ),
                    |adjustment| adjustment.photo.exposure = 0.,
                );
            }
        });
        let (responses, pick) = ui::white_balance_section(
            ui,
            "photo-white-balance",
            &mut photo.wb,
            ui::ColorControl::WhiteBalance,
            editable,
            can_pick,
        );
        for response in responses {
            self.photo_control(response, |adjustment| adjustment.photo.wb = photo.wb);
        }
        if pick && self.prepare_tool() {
            self.retain_photo_interaction(cx.spawn(super::white_balance::pick_layer));
        }
        ui.add_enabled_ui(editable, |ui| {
            let defaults = AdjustmentLayerSettings::default();
            let ranges_changed =
                photo.shadows != defaults.shadows || photo.highlights != defaults.highlights;
            let changed = ranges_changed
                || photo.contrast != defaults.contrast
                || photo.pivot != defaults.pivot
                || photo.tone_colour_preservation != defaults.tone_colour_preservation;
            let summary = if ranges_changed {
                format!(
                    "{:.2} · S {:+.2} · H {:+.2}",
                    photo.contrast, photo.shadows, photo.highlights
                )
            } else {
                format!(
                    "{:.2} · Pivot {:.3} · Preserve {:.2}",
                    photo.contrast, photo.pivot, photo.tone_colour_preservation
                )
            };
            let (_, action) = ui::section(
                ui,
                "photo-contrast",
                "Tone",
                ui::SectionHeader {
                    summary: &summary,
                    changed,
                    reset: Some(changed),
                    tool: None,
                    default_open: Some(true),
                },
                |ui| {
                    let response = ui::ParameterRow::new(
                        "contrast",
                        "Contrast",
                        crate::photographic::stages::grading::CONTRAST_RANGE,
                    )
                    .default_value(defaults.contrast)
                    .help("Adjust contrast around Pivot; 1 leaves contrast unchanged.")
                    .show(ui, &mut photo.contrast)
                    .edit;
                    self.photo_control(response, |adjustment| {
                        adjustment.photo.contrast = photo.contrast
                    });
                    let response = ui::ParameterRow::new("pivot", "Pivot", 0.01..=1.0)
                        .default_value(defaults.pivot)
                        .step(0.001)
                        .decimals(3)
                        .logarithmic(true)
                        .help("Set the brightness that contrast pivots around.")
                        .show(ui, &mut photo.pivot)
                        .edit;
                    self.photo_control(response, |adjustment| adjustment.photo.pivot = photo.pivot);

                    let max_ev = crate::photographic::stages::grading::MAX_TONAL_EV;
                    let response =
                        ui::ParameterRow::new("photo-shadows", "Shadows", -max_ev..=max_ev)
                            .default_value(defaults.shadows)
                            .unit("EV")
                            .help("Adjust tones below middle grey, with more effect toward black.")
                            .show(ui, &mut photo.shadows)
                            .edit;
                    self.photo_control(response, |adjustment| {
                        adjustment.photo.shadows = photo.shadows
                    });

                    let response =
                        ui::ParameterRow::new("photo-highlights", "Highlights", -max_ev..=max_ev)
                            .default_value(defaults.highlights)
                            .unit("EV")
                            .help("Adjust tones above middle grey, with more effect toward white.")
                            .show(ui, &mut photo.highlights)
                            .edit;
                    self.photo_control(response, |adjustment| {
                        adjustment.photo.highlights = photo.highlights
                    });

                    let response = ui::ParameterRow::new(
                        "tone-colour-preservation",
                        "Preserve",
                        0.0..=1.0,
                    )
                    .default_value(defaults.tone_colour_preservation)
                    .help("Restore pre-Tone hue and chroma while keeping the adjusted lightness.")
                    .show(ui, &mut photo.tone_colour_preservation)
                    .edit;
                    self.photo_control(response, |adjustment| {
                        adjustment.photo.tone_colour_preservation = photo.tone_colour_preservation
                    });
                },
            );
            if action.reset {
                self.photo_control(
                    ui::ControlResponse::action(
                        ui.make_persistent_id("reset-photo-contrast"),
                        true,
                    ),
                    |adjustment| {
                        adjustment.photo.contrast = defaults.contrast;
                        adjustment.photo.pivot = defaults.pivot;
                        adjustment.photo.tone_colour_preservation =
                            defaults.tone_colour_preservation;
                        adjustment.photo.shadows = defaults.shadows;
                        adjustment.photo.highlights = defaults.highlights;
                    },
                );
            }
            let changed =
                photo.saturation != defaults.saturation || photo.vibrance != defaults.vibrance;
            let (_, action) = ui::section(
                ui,
                "photo-saturation",
                "Saturation",
                ui::SectionHeader {
                    summary: &format!("{:.2} · Vibrance {:+.2}", photo.saturation, photo.vibrance),
                    changed,
                    reset: Some(changed),
                    tool: None,
                    default_open: Some(true),
                },
                |ui| {
                    let response = ui::ParameterRow::new("saturation", "Saturation", 0.0..=2.0)
                        .default_value(defaults.saturation)
                        .help("0 makes the image grey; 1 leaves overall colour strength unchanged.")
                        .show(ui, &mut photo.saturation)
                        .edit;
                    self.photo_control(response, |adjustment| {
                        adjustment.photo.saturation = photo.saturation
                    });
                    let response = ui::ParameterRow::new("vibrance", "Vibrance", -1.0..=1.0)
                        .default_value(defaults.vibrance)
                        .help("Boost or mute weaker colours more than already-strong colours.")
                        .show(ui, &mut photo.vibrance)
                        .edit;
                    self.photo_control(response, |adjustment| {
                        adjustment.photo.vibrance = photo.vibrance
                    });
                },
            );
            if action.reset {
                self.photo_control(
                    ui::ControlResponse::action(
                        ui.make_persistent_id("reset-photo-saturation"),
                        true,
                    ),
                    |adjustment| {
                        adjustment.photo.saturation = defaults.saturation;
                        adjustment.photo.vibrance = defaults.vibrance;
                    },
                );
            }
        });
    }

    pub(super) fn adjustment_layer_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) {
        let editable = !self.interaction_blocked();
        let can_pick = self.photo_pick_available();
        let target = self.adjustment_layer_target();
        let records = self
            .document
            .visit
            .current_source
            .and_then(|id| {
                self.document
                    .project_snapshot()
                    .source(id)
                    .ok()
                    .and_then(|source| source.adjustment_layers.as_ref())
                    .map(|layers| layers.layers.clone())
            })
            .unwrap_or_default();
        let selected = match target {
            Target::None => None,
            Target::Layer(id) => records.iter().find(|record| record.id == id),
        };
        let adjustment = selected.map(|record| record.adjustment);
        let available = self.adjustment_layer_actions_available() && ui.is_enabled();
        self.document
            .visit
            .adjustment_layers
            .reorder
            .update(ui.ctx(), available);
        let mut action = None;
        let mut rename_finish = None;
        let mut invert_action = None;
        let mut creation = None;

        let mut start_drag = None;
        let mut drop = None;
        // Keep layer management independent of photographic-control widget IDs.
        let panel_expanded = ui.push_id("adjustment-layers", |ui| {
            if std::mem::take(&mut self.document.visit.adjustment_layers.reveal) {
                ui.scroll_to_cursor(Some(egui::Align::Min));
            }
            let title = selected.map_or_else(|| "Layers".into(), |record| format!("Layers: {}", record.name));
            let (body, _) = ui::section_with_lead(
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
                    let (overlay, requested_creation) = ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut overlay = None;
                            let mut creation = None;
                            if selected.is_some_and(|record| record.adjustment.mask != (crate::adjustment_layers::AdjustmentLayerCoverage::Global {})) {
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
                                    overlay = Some(Action::Overlay(show));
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
                                action = Some(Action::CreateGlobal);
                            }
                            for (icon, name, radial, help) in [
                                (
                                    ui::icons::Icon::AddRadialGradient,
                                    "Add radial",
                                    true,
                                    "Add radial gradient",
                                ),
                                (
                                    ui::icons::Icon::AddLinearGradient,
                                    "Add linear",
                                    false,
                                    "Add linear gradient",
                                ),
                            ] {
                                if ui::icons::button(ui, icon, self.tool_start_available() && self.document.project.input.ready(), name, help)
                                    .clicked()
                                {
                                    creation = Some(radial);
                                }
                            }
                            (overlay, creation)
                        }).inner
                    }).inner;
                    if overlay.is_some() {
                        action = overlay;
                    }
                    creation = requested_creation;
                    ui.add_enabled_ui(available, |ui| {
                        if records.is_empty() {
                            ui.weak("Add a layer to adjust this photo.");
                        }
                        for record in records.iter().rev() {
                            ui.push_id((self.document.visit.current_source, record.id), |ui| {
                                if let Some((source, id, text)) =
                                    &mut self.document.visit.adjustment_layers.rename
                                    && Some(*source) == self.document.visit.current_source
                                    && *id == record.id
                                {
                                    let rename_id = ui.make_persistent_id("rename-input");
                                    // Escape clears egui focus before widgets run; retain its previous owner.
                                    let cancel = ui.memory(|memory| {
                                        memory.has_focus(rename_id)
                                            || memory.had_focus_last_frame(rename_id)
                                    }) && !egui::Popup::is_any_open(ui.ctx())
                                        && ui.input_mut(|input| {
                                            input.consume_key(
                                                egui::Modifiers::NONE,
                                                egui::Key::Escape,
                                            )
                                        });
                                    let response = ui
                                        .add_sized(
                                            [ui.available_width(), ui::CONTROL_HEIGHT],
                                            egui::TextEdit::singleline(text)
                                                .id(rename_id)
                                                .hint_text("Adjustment name"),
                                        )
                                        .on_hover_text(
                                            "Enter or focus loss renames; Escape cancels.",
                                        );

                                    if std::mem::take(
                                        &mut self.document.visit.adjustment_layers.rename_focus,
                                    ) {
                                        response.request_focus();
                                    }
                                    if cancel {
                                        rename_finish = Some(Action::RenameCancel);
                                    } else if response.lost_focus() {
                                        rename_finish = Some(if text.trim().is_empty() {
                                            Action::RenameCancel
                                        } else {
                                            Action::Rename(*id, text.clone())
                                        });
                                    }
                                } else {
                                    let mut enabled = record.adjustment.enabled;
                                    let edit_name = format!("Edit {}", record.name);
                                    let editing = self.mask_target() == Some(record.id);
                                    let edit = (record.adjustment.mask != (crate::adjustment_layers::AdjustmentLayerCoverage::Global {})).then(|| {
                                        ui::ToolButton::tool(
                                            ui::icons::Icon::Edit,
                                            &edit_name,
                                            if editing { "Finish editing mask" } else { "Edit mask" },
                                            editing,
                                        ).enabled(editing || self.mask_tool_available())
                                    });
                                    let (row, toggle, edit) = ui::draggable_icon_row(
                                        ui,
                                        mask_icon(record.adjustment.mask),
                                        &record.name,
                                        target == Target::Layer(record.id),
                                        Some(&mut enabled),
                                        edit,
                                    );
                                    if edit.is_some_and(|response| response.clicked()) {
                                        action = Some(Action::Edit(record.id));
                                    }

                                    let key = OrderKey(record.id);
                                    row.dnd_set_drag_payload(key);
                                    if row.drag_started() {
                                        start_drag = Some(key);
                                    }
                                    let rect = toggle
                                        .as_ref()
                                        .map_or(row.rect, |toggle| row.rect.union(toggle.rect));
                                    let destination = ui.interact(
                                        rect,
                                        row.id.with("drop"),
                                        egui::Sense::hover(),
                                    );
                                    if available
                                        && let Some(payload) =
                                            destination.dnd_hover_payload::<OrderKey>()
                                        && self.document.visit.adjustment_layers.reorder.0 == Some(*payload)
                                    {
                                        let below = ui.input(|input| {
                                            input
                                                .pointer
                                                .interact_pos()
                                                .is_some_and(|point| point.y >= rect.center().y)
                                        });
                                        let (position, y) = if below {
                                            (DropPosition::Below(record.id), rect.bottom())
                                        } else {
                                            (DropPosition::Above(record.id), rect.top())
                                        };
                                        ui.painter().line_segment(
                                            [
                                                egui::pos2(rect.left(), y),
                                                egui::pos2(rect.right(), y),
                                            ],
                                            ui.visuals().selection.stroke,
                                        );
                                        if let Some(payload) =
                                            destination.dnd_release_payload::<OrderKey>()
                                        {
                                            drop = Some((*payload, position));
                                        }
                                    }
                                    if toggle.is_some_and(|response| response.changed()) {
                                        action = Some(Action::Enable(record.id, enabled));
                                    } else if row.double_clicked() {
                                        action = Some(Action::RenameStart(record.id));
                                    } else if row.clicked() {
                                        row.request_focus();
                                        action = Some(Action::Select(Target::Layer(record.id)));
                                    } else if target == Target::Layer(record.id)
                                        && self.document.visit.adjustment_layers.reorder.0.is_none()
                                        && ui::focused_delete(&row, &self.workspace_input)
                                    {
                                        action = Some(Action::Delete(record.id));
                                    }
                                }
                            });
                        }
                        if let Some(adjustment) = adjustment {
                            ui.add_space(6.);
                            ui.add_enabled_ui(adjustment.enabled, |ui| {
                                ui.push_id(("mask-input", self.document.visit.current_source, target), |ui| {
                                    ui.add_enabled_ui(adjustment.strength > 0., |ui| {
                                        let mut invert = adjustment.invert;
                                        if adjustment.mask
                                            != (crate::adjustment_layers::AdjustmentLayerCoverage::Global {})
                                            && ui.checkbox(&mut invert, "Invert mask").changed()
                                            && let Target::Layer(id) = target
                                        {
                                            invert_action = Some((id, invert));
                                        }
                                    });
                                    let mut strength = adjustment.strength;
                                    let response = ui::ParameterRow::new(
                                        "strength", "Strength", 0.0..=1.0,
                                    )
                                    .default_value(1.)
                                    .help("Scale the adjustment from no effect to full strength.")
                                    .show(ui, &mut strength)
                                    .edit;
                                    self.photo_control(response, |adjustment| adjustment.strength = strength);
                                    ui.add_enabled_ui(adjustment.strength > 0., |ui| {
                                        if let crate::adjustment_layers::AdjustmentLayerCoverage::Radial {
                                            mut feather,
                                            ..
                                        } = adjustment.mask
                                        {
                                            let response = ui::ParameterRow::new(
                                                "feather", "Feather", 0.0..=1.0,
                                            )
                                            .default_value(super::mask_editor::DEFAULT_RADIAL_FEATHER)
                                            .help(
                                                "Soften the oval's edge; 0 is hard, 1 fades across the full radius.",
                                            )
                                            .show(ui, &mut feather)
                                            .edit;
                                            self.photo_control(response, |adjustment| {
                                                if let crate::adjustment_layers::AdjustmentLayerCoverage::Radial { feather: value, .. } = &mut adjustment.mask { *value = feather; }
                                            });
                                        }
                                    });
                                });
                            });
                        }
                    });
                },
            );
            body.is_some()
        }).inner;
        self.document.visit.adjustment_layers.panel_collapsed = !panel_expanded;

        if action
            .as_ref()
            .is_some_and(|action| !matches!(action, Action::Select(_)))
            || rename_finish.is_some()
            || creation.is_some()
            || start_drag.is_some()
        {
            ui.ctx().memory_mut(|memory| {
                if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
        }
        let editable = editable
            && selected
                .is_some_and(|record| record.adjustment.enabled && record.adjustment.strength > 0.)
            && self.adjustment_layer_actions_available();

        ui.push_id(
            ("photo-input", self.document.visit.current_source, target),
            |ui| {
                self.photographic_controls(
                    ui,
                    cx,
                    adjustment
                        .map(|adjustment| adjustment.photo)
                        .unwrap_or_default(),
                    editable,
                    can_pick
                        && selected.is_some_and(|record| {
                            record.adjustment.enabled && record.adjustment.strength > 0.
                        }),
                )
            },
        );
        if let Some((id, invert)) = invert_action
            && let Err(error) = self.edit_adjustment_layers(|layers| {
                record_mut(layers, id)?.adjustment.invert = invert;
                Ok(())
            })
        {
            self.status = format!("Adjustment edit rejected: {error}");
        }
        if let Some(rename) = rename_finish {
            self.apply_adjustment_layer_action(rename, cx);
        }
        if let Some(action) = action {
            self.apply_adjustment_layer_action(action, cx);
            ui.ctx().request_repaint();
        }

        if let Some(key) = start_drag {
            self.document.visit.adjustment_layers.reorder.0 = Some(key);
        }
        if let Some((key, position)) = drop {
            apply_drop(self, key, position);
            ui.ctx().request_repaint();
        }
        if !panel_expanded || ui.input(|input| input.pointer.any_released()) {
            self.document
                .visit
                .adjustment_layers
                .reorder
                .cancel(ui.ctx());
        }

        if let Some(radial) = creation {
            if radial {
                self.begin_radial_mask(None);
            } else {
                self.begin_linear_mask(None);
            }
            ui.ctx().request_repaint();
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

fn mask_icon(mask: crate::adjustment_layers::AdjustmentLayerCoverage) -> ui::icons::Icon {
    match mask {
        crate::adjustment_layers::AdjustmentLayerCoverage::Global {} => {
            ui::icons::Icon::GlobalAdjustmentLayer
        }
        crate::adjustment_layers::AdjustmentLayerCoverage::Linear { .. } => {
            ui::icons::Icon::LinearGradient
        }
        crate::adjustment_layers::AdjustmentLayerCoverage::Radial { .. } => {
            ui::icons::Icon::RadialGradient
        }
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
