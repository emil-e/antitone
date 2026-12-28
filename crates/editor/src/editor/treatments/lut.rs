use super::*;

impl RenderingPanel {
    pub(super) fn clear_lut(&mut self) -> Result<(), Error> {
        self.picker = None;
        self.preparation.take();
        if self
            .writer
            .reader()
            .accepted()?
            .project
            .rendering
            .lut
            .is_some()
        {
            let mut edit = self.writer.edit("LUT")?;
            edit.update(|project| project.rendering.lut = None)?;
            self.writer.commit(edit)?;
        }
        Ok(())
    }

    pub(in crate::editor) fn imported_lut_controls(
        &mut self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        lead: ui::SectionLead,
        picker: &mut crate::editor::file_picker::FilePicker,
    ) {
        let Ok(document) = self.writer.reader().accepted() else {
            return;
        };
        let loaded = self.session.library.0.borrow();
        let labels = loaded_lut_labels(&loaded);
        let accepted = document.project.rendering.lut.as_ref();
        let name = accepted.map_or_else(
            || "None".to_owned(),
            |asset| {
                loaded
                    .iter()
                    .position(|entry| entry.id() == asset.id())
                    .map_or_else(|| asset.display_name().to_owned(), |i| labels[i].clone())
            },
        );
        let changed = accepted.is_some();
        let mut choice = None;
        let preparing = self.pending_lut().is_some();
        let mut clear = false;
        let mut import = false;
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
                    for (asset, label) in loaded.iter().zip(&labels) {
                        let selected = !preparing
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
        drop(loaded);
        if clear && let Err(error) = self.clear_lut() {
            pass.cx.report(failure(error.to_string()));
        }
        if import {
            let choice = picker.pick_file(&pass.cx, "Load ACEScct / AP1 LUT", "3D LUT", &["cube"]);
            let request = self.lut_request();
            self.picker = pass.cx.spawn(async move |cx| {
                if let Some(path) = choice.await {
                    request.start(Source::Imported(path), &cx);
                }
            });
        } else if let Some(source) = choice {
            self.select_treatment(source, &pass.cx);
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
