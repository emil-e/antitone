use super::{Editor, InputSettings, UiContext, editing::ProjectEdit, ui};

impl Editor {
    pub(super) fn input_mode_control(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        let negative = self.input().is_negative();
        let next = ui::input_selector(ui, negative, !self.tool_interacting());
        if next != negative {
            let target = if next {
                InputSettings::default()
            } else {
                InputSettings::Digital
            };
            self.request_input(target, cx);
        }
    }

    pub(super) fn request_input(&mut self, target: InputSettings, cx: &UiContext<'_, Self>) {
        if target.is_negative() == self.document.project.input.is_negative() {
            return;
        }
        let edit = match self.edit_project("Input stage") {
            Ok(edit) => edit,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        let discards_settings = !target.is_negative()
            && (self.document.project.input.has_stage_settings()
                || self.document.project.flat_field().is_some());
        if discards_settings {
            let response = self.dialogs.show(move |context, id, escape| {
                ui::DecisionDialog::new(
                    "Switch input stage?",
                    "Switching to Digital discards the Film negative settings, including calibration, flat-field correction, and noise reduction. Your source files are not changed.",
                    "Switch stage",
                ).destructive().show(context, id, escape)
            });
            self.document.input_change = cx.spawn(move |cx| async move {
                let confirmed = response.await == Ok(ui::DialogChoice::Confirm);
                cx.update(|editor| {
                    editor.document.input_change = None;
                    if confirmed {
                        editor.publish_input(edit, target, &cx);
                    }
                });
            });
        } else {
            self.publish_input(edit, target, cx);
        }
    }

    #[cfg(test)]
    pub(super) fn apply_input(&mut self, target: InputSettings, cx: &UiContext<'_, Self>) {
        match self.edit_project("Input stage") {
            Ok(edit) => self.publish_input(edit, target, cx),
            Err(error) => self.status = error.to_string(),
        }
    }

    fn publish_input(
        &mut self,
        mut edit: ProjectEdit,
        target: InputSettings,
        cx: &UiContext<'_, Self>,
    ) {
        let stage_changed = self.document.project.input.is_negative() != target.is_negative();
        edit.update(|project| {
            project.input = target;
            if stage_changed {
                project.flat_field = None;
            }
        });
        if let Err(error) = self.commit_project(edit) {
            self.status = error.to_string();
            return;
        }
        self.document.source = !target.ready();
        if stage_changed {
            self.reinterpret_input(cx);
        }
    }

    pub(super) fn retire_input_mode(&mut self) {
        self.document.gamma_pivot.retire_gesture();
        self.cancel_spatial();
        self.document.hosted_tool = Default::default();
    }

    fn reinterpret_input(&mut self, cx: &UiContext<'_, Self>) {
        self.document.source = !self.document.project.input.ready();
        self.document
            .state
            .capture_initialization(&self.document.initialization);
        self.retire_input_mode();
        self.reinterpret_photo();
        if let Some(id) = self.document.visit.current_source
            && let Ok(path) = self.document.source_path(id)
        {
            self.start_source_acquisition(path, cx);
        }
    }
}
