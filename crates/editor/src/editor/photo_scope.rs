use super::{Editor, document_scope::DocumentScope, viewer::PhotoView};
use std::rc::Rc;

#[cfg(test)]
mod tests;

/// The photograph and all workspace interactions that retire on departure.
pub(super) struct PhotoScope {
    view: PhotoView,
    pub adjustment_layers: super::adjustment_layers::Layers<dyn super::tool::WorkspaceTool>,
    pub grade_control: super::editing::controls::Control,
    pub tools: super::tool::ToolHost<dyn super::tool::WorkspaceTool>,
    pub crop: super::crop_editor::ManualCrop<dyn super::tool::WorkspaceTool>,
    pub repair: super::repair::ManualRepair<dyn super::tool::WorkspaceTool>,
    pub find_dust: super::tool::Installation,

    pub selection_timing: Option<std::sync::Arc<super::SelectionTiming>>,

    pub return_notice: Option<String>,
    pub picker: Rc<super::picking::Picker<dyn super::tool::WorkspaceTool>>,

    #[cfg(test)]
    pub measurement_gate: Option<super::measurement::testing::Gate>,
    pub interaction_action: Option<crate::application::Task<()>>,
}

impl PhotoScope {
    pub(super) fn new(
        host: &super::tool::ToolHost<dyn super::tool::WorkspaceTool>,
        view: PhotoView,
        writer: super::editing::session::Writer,
    ) -> Self {
        let tools = host.another_scope();
        let photo = view.handle();
        Self {
            view,
            picker: Rc::new(super::picking::Picker::new(photo.clone(), tools.handle())),
            repair: super::repair::ManualRepair::new(photo.clone(), writer.clone(), tools.handle()),
            adjustment_layers: super::adjustment_layers::Layers::new(photo, writer, tools.handle()),
            grade_control: Default::default(),
            tools,
            crop: Default::default(),

            find_dust: Default::default(),

            selection_timing: None,
            return_notice: None,

            #[cfg(test)]
            measurement_gate: None,
            interaction_action: None,
        }
    }
}

impl DocumentScope {
    pub(super) fn view(&self) -> &PhotoView {
        &self.visit.view
    }
}

impl Editor {
    pub(super) fn retain_photo_interaction(&mut self, task: Option<crate::application::Task<()>>) {
        if task.is_none() {
            self.status.set("Application stopped");
        }
        self.document.visit.interaction_action = task;
    }

    #[cfg(test)]
    pub(super) fn visit_lifetime(&self) -> super::viewer::PhotoHandle {
        self.document.view().handle()
    }

    #[cfg(test)]
    pub(super) fn reinterpret_photo(&mut self) {
        let id = self.document.view().id();
        self.begin_visit(id);
    }

    #[cfg(test)]
    pub(super) fn replace_photo_scope(&mut self, source: Option<super::SourceId>) {
        let visit = &self.document.visit;
        let viewport = self.document.view().viewport();
        // Temporary reference views retire gestures, not the selected layer's identity.
        let selection =
            (self.document.view().id() == source).then(|| visit.adjustment_layers.target());

        self.begin_visit(source);
        self.document.view().set_viewport(viewport);
        if let Some(target) = selection {
            self.select_adjustment_layer(target);
        }
    }

    pub(super) fn begin_visit(&mut self, source: Option<super::SourceId>) {
        self.canvas_frame = Default::default();
        self.document.reset_view(source);
    }
}
