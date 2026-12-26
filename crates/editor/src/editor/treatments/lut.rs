use super::*;

impl Editor {
    pub(in crate::editor) fn clear_lut(&mut self) {
        if self.dialogs.is_open() {
            return;
        }
        self.document.lut.pending = None;
        if self.document.accepted().project.rendering.lut.is_some() {
            self.set_lut(None);
        }
    }

    pub(in crate::editor) fn remember_imported_lut(&mut self) {
        let document = self.document.accepted();
        let Some(asset) = document.project.rendering.lut.as_ref() else {
            return;
        };
        if let Some(existing) = self
            .treatments
            .loaded
            .iter_mut()
            .find(|entry| entry.id() == asset.id())
        {
            *existing = asset.clone();
        } else {
            self.treatments.loaded.push(asset.clone());
        }
    }
    pub(super) fn imported_lut_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        lead: ui::SectionLead,
    ) {
        let labels = loaded_lut_labels(&self.treatments.loaded);
        let document = self.document.accepted();
        let accepted = document.project.rendering.lut.as_ref();
        let name = accepted.map_or_else(
            || "None".to_owned(),
            |asset| {
                self.treatments
                    .loaded
                    .iter()
                    .position(|entry| entry.id() == asset.id())
                    .map_or_else(|| asset.display_name().to_owned(), |i| labels[i].clone())
            },
        );
        let changed = accepted.is_some();
        let mut choice = None;
        let mut clear = false;
        let mut import = false;
        ui.add_enabled_ui(self.treatment_request_allowed(), |ui| {
            let (_, action) = ui::section_with_lead(
                ui,
                "rendering-lut",
                "LUT",
                ui::SectionHeader {
                    summary: &name,
                    changed,
                    reset: Some(changed),
                    tool: None,
                    default_open: Some(true),
                },
                lead,
                |ui| {
                    ui::inspector_dropdown(ui, "creative-lut", "LUT", &name, |ui| {
                        if ui.selectable_label(!changed, "None").clicked() && changed {
                            clear = true;
                        }
                        for (asset, label) in self.treatments.loaded.iter().zip(&labels) {
                            let selected = self.document.lut.pending.is_none()
                                && accepted.is_some_and(|current| current.id() == asset.id());
                            if ui
                                .push_id(asset.id(), |ui| ui.selectable_label(selected, label))
                                .inner
                                .clicked()
                                && !selected
                            {
                                choice = Some(Source::Loaded(asset.clone()));
                            }
                        }
                        ui.separator();
                        ui.small("ACEScct / AP1 (D60) input and output");
                        ui.small("Applied before Reproduction");
                        if ui.selectable_label(false, "Load LUT…").clicked() {
                            import = true;
                            ui.close();
                        }
                    });
                },
            );
            clear |= action.reset;
        });
        if clear {
            self.clear_lut();
        }
        if import {
            let choice = self.file_picker.pick_file(
                &self.context(cx),
                "Load ACEScct / AP1 LUT",
                "3D LUT",
                &["cube"],
            );
            self.document.lut.picker = cx.spawn(move |cx| async move {
                if let Some(path) = choice.await {
                    cx.update(|editor| editor.select_treatment(Source::Imported(path), &cx));
                }
            });
        } else if let Some(source) = choice {
            self.select_treatment(source, cx);
        }
    }
}

pub(super) fn loaded_lut_labels(assets: &[Arc<LutAsset>]) -> Vec<String> {
    let mut used: HashSet<String> = ["None".into(), "Load LUT…".into()].into_iter().collect();
    assets
        .iter()
        .map(|asset| {
            let base = asset.display_name();
            let mut name = base.to_owned();
            let mut suffix = 2;
            while !used.insert(name.clone()) {
                name = format!("{base} ({suffix})");
                suffix += 1;
            }
            name
        })
        .collect()
}
