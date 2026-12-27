use super::{
    InputSettings, context::Context, conversion_ui::InterpretationPanel, editing::ProjectEdit,
    photo_scope::Photos, ui,
};
use std::rc::Rc;

impl InterpretationPanel {
    pub(super) fn input_mode_control(
        &mut self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        photos: &Rc<Photos>,
    ) {
        let Ok(project) = photos.writer.reader().effective() else {
            return;
        };
        let negative = project.input.is_negative();
        let next = ui::input_selector(
            ui,
            negative,
            !pass.input.is_blocked() && !photos.tools.occupied(),
        );
        if next != negative {
            let target = if next {
                InputSettings::default()
            } else {
                InputSettings::Digital {}
            };
            self.request_input(photos, target, &pass.cx);
        }
    }

    fn request_input(&mut self, photos: &Rc<Photos>, target: InputSettings, cx: &Context<'_>) {
        let writer = &photos.writer;
        let Ok(document) = writer.reader().accepted() else {
            return;
        };
        let input = &document.project.input;
        if !cx.input_available() || target.is_negative() == input.is_negative() {
            return;
        }
        let edit = match writer.edit("Input stage") {
            Ok(edit) => edit,
            Err(error) => {
                cx.status(error.to_string());
                return;
            }
        };
        if !target.is_negative() && input.has_stage_settings() {
            let photos = Rc::downgrade(photos);
            let response = cx.dialog(move |context, id, escape| {
                ui::DecisionDialog::new(
                    "Switch input stage?",
                    "Switching to Digital discards the Film setup, including scan orientation, calibration, white balance, and exposure. Your source files and individual photo edits are not changed.",
                    "Switch stage",
                ).destructive().show(context, id, escape)
            });
            self.confirmation = cx.spawn(async move |cx| {
                if response.await == Ok(ui::DialogChoice::Confirm)
                    && let Some(photos) = photos.upgrade()
                {
                    photos.publish_input(edit, target, &cx);
                }
                cx.request_repaint();
            });
        } else {
            photos.publish_input(edit, target, cx);
        }
    }

    #[cfg(test)]
    pub(super) fn confirming(&self) -> bool {
        self.confirmation
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }
}

impl Photos {
    fn publish_input(
        self: &Rc<Self>,
        mut edit: ProjectEdit,
        target: InputSettings,
        cx: &Context<'_>,
    ) {
        let Ok(document) = self.writer.reader().accepted() else {
            return;
        };
        let stage_changed = document.project.input.is_negative() != target.is_negative();
        let ready = target.ready();
        if let Err(error) = edit
            .update(|project| project.input = target)
            .and_then(|()| self.writer.commit(edit))
        {
            cx.status(error.to_string());
            return;
        }
        self.visit.borrow().view.set_source(!ready);
        if stage_changed {
            self.retire_input_mode(cx);
            self.retain_source_evidence();
            self.reload(cx);
        }
    }
}

#[cfg(test)]
impl super::Editor {
    pub(super) fn request_input(&mut self, target: InputSettings, cx: &super::UiContext<'_, Self>) {
        self.document.interpretation.request_input(
            &self.document.photos,
            target,
            &self.context(cx),
        );
    }

    pub(super) fn apply_input(&mut self, target: InputSettings, cx: &super::UiContext<'_, Self>) {
        match self.edit_project("Input stage") {
            Ok(edit) => self
                .document
                .photos
                .publish_input(edit, target, &self.context(cx)),
            Err(error) => self.status.set(error.to_string()),
        }
    }
}
