//! Workspace entry points for the document's Analyze operation.
use super::{Analyze, Mode, replaces_photos};
use crate::editor::{context::Context, ui, viewer, workspace::Presentation};
use std::rc::{Rc, Weak};

impl Analyze {
    pub(in crate::editor) fn request(self: &Rc<Self>, mode: Mode, cx: &Context<'_>) {
        if !cx.input_available() {
            return;
        }
        let Some(document) = self.available() else {
            return;
        };
        let inputs = self.services.capture();
        if mode == Mode::Automatic && replaces_photos(&document) {
            let response = cx.dialog(|context, id, escape| {
                ui::DecisionDialog::new(
                    "Replace Photo edits?",
                    "Analyzing the roll replaces Photo adjustments on every photo, including local layers and masks. You can undo the result.",
                    "Analyze roll",
                )
                .destructive()
                .show(context, id, escape)
            });
            let owner = Rc::downgrade(self);
            let task = cx.spawn(async move |cx| {
                if response.await == Ok(ui::DialogChoice::Confirm)
                    && cx.wait_for_dialogs().await.is_some()
                    && let Some(owner) = owner.upgrade()
                    && owner.available().is_some()
                    && cx.input_available()
                    && owner.launch(Some(document), inputs, &cx).is_some()
                {
                    cx.request_repaint();
                }
            });
            self.decision.replace(task);
            return;
        }
        let automatic = (mode == Mode::Automatic).then_some(document);
        self.launch(automatic, inputs, cx);
    }

    pub(in crate::editor) fn dismiss(&self) {
        if self.installation.borrow().dismiss()
            && let Some(presentation) = self.presentation.upgrade()
        {
            presentation.clear_canvas();
        }
    }
}

pub(super) fn finish(presentation: &Weak<Presentation>, viewer: &viewer::Handle, accepted: bool) {
    if let Some(presentation) = presentation.upgrade() {
        presentation.clear_canvas();
    }
    if accepted {
        viewer.current().set_source(false);
    }
}

#[cfg(test)]
impl crate::editor::Editor {
    pub(in crate::editor) fn request_analysis(&self, cx: &crate::application::UiContext<'_, Self>) {
        self.document
            ._analysis
            .request(Mode::Automatic, &self.context(cx));
    }

    pub(in crate::editor) fn request_manual_analysis(
        &self,
        cx: &crate::application::UiContext<'_, Self>,
    ) {
        self.document
            ._analysis
            .request(Mode::Manual, &self.context(cx));
    }

    pub(in crate::editor) fn analysis_inputs(&self) -> super::Inputs {
        self.document._analysis.services.capture()
    }
}
