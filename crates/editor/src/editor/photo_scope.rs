use super::Editor;
use std::rc::Rc;

#[cfg(test)]
mod tests;

/// Workspace interactions and selection feedback for the viewer’s current visit.
pub(super) struct PhotoScope {
    pub adjustment_layers: super::AdjustmentLayerEditor,
    pub control: Option<super::editing::controls::Gesture>,
    pub tools: super::tool::ToolHost<dyn super::tool::WorkspaceTool>,
    pub crop: super::crop_editor::ManualCrop<dyn super::tool::WorkspaceTool>,
    pub dust: super::dust::PhotoState,
    pub masks: super::mask_editor::MaskEditor,

    pub selection_timing: Option<std::sync::Arc<super::SelectionTiming>>,
    // A cached preview may arrive only while the native request is outstanding.
    pub preview_lookup: Option<crate::application::Task<()>>,
    pub pending_preview: Option<super::thumbnails::SelectedPreview>,
    pub return_notice: Option<String>,
    pub picker: Rc<super::picking::Picker<dyn super::tool::WorkspaceTool>>,
    pub analysis_view: super::analysis::ReviewView,

    #[cfg(test)]
    pub measurement_gate: Option<super::measurement::testing::Gate>,
    pub interaction_action: Option<crate::application::Task<()>>,
}

impl PhotoScope {
    pub(super) fn new(
        host: &super::tool::ToolHost<dyn super::tool::WorkspaceTool>,
        viewer: super::viewer::Handle,
    ) -> Self {
        let tools = host.another_scope();
        Self {
            picker: Rc::new(super::picking::Picker::new(viewer, tools.handle())),
            adjustment_layers: Default::default(),
            control: None,
            tools,
            crop: Default::default(),

            dust: Default::default(),
            masks: Default::default(),

            selection_timing: None,
            preview_lookup: None,
            pending_preview: None,
            return_notice: None,
            analysis_view: Default::default(),

            #[cfg(test)]
            measurement_gate: None,
            interaction_action: None,
        }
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
    pub(super) fn visit_lifetime(&self) -> std::sync::Weak<()> {
        self.document.viewer.lifetime()
    }

    #[cfg(test)]
    pub(super) fn reinterpret_photo(&mut self) {
        let id = self.document.viewer.id();
        self.document.viewer.reset(id);
        self.begin_visit();
    }

    #[cfg(test)]
    pub(super) fn replace_photo_scope(&mut self, source: Option<super::SourceId>) {
        let visit = &self.document.visit;
        let viewport = self.document.viewer.viewport();
        // Temporary reference views retire gestures, not the selected layer's identity.
        let layers =
            (self.document.viewer.id() == source).then(|| visit.adjustment_layers.selection_only());

        self.document.viewer.reset(source);
        self.begin_visit();
        self.document.viewer.set_viewport(viewport);
        if let Some(layers) = layers {
            self.document.visit.adjustment_layers = layers;
        }
    }

    pub(super) fn begin_visit(&mut self) {
        self.canvas_frame = Default::default();
        self.document.visit = PhotoScope::new(&self.document.tools, self.document.viewer.handle());
    }
}
