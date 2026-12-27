use super::{Editor, conversion_ui::picks, document_scope::DocumentScope, viewer::PhotoView};
use std::{
    cell::{Ref, RefCell, RefMut},
    rc::Rc,
};

#[cfg(test)]
mod tests;

/// The photograph and all workspace interactions that retire on departure.
pub(super) struct PhotoScope {
    pub view: PhotoView,
    pub panel: super::photo_panel::PhotoPanel,
    pub tools: super::tool::ToolHost,
    pub crop: super::crop_editor::ManualCrop,
    pub repair: super::repair::ManualRepair,
    pub find_dust: super::tool::Installation,

    pub selection_timing: Option<std::sync::Arc<super::SelectionTiming>>,

    pub return_notice: Option<String>,
    #[cfg(test)]
    pub picker: Rc<super::picking::Picker>,
    #[cfg(test)]
    pub measurement_gate: Rc<std::cell::RefCell<Option<super::measurement::testing::Gate>>>,
    pub conversion: Rc<picks::Picks>,
}

impl PhotoScope {
    pub(super) fn new(
        host: &super::tool::ToolHost,
        view: PhotoView,
        writer: super::editing::session::Writer,
        services: super::measurement::Services,
    ) -> Self {
        let tools = host.another_scope();
        let photo = view.handle();
        let picker = Rc::new(super::picking::Picker::new(photo.clone(), tools.handle()));
        let layers =
            super::adjustment_layers::Layers::new(photo.clone(), writer.clone(), tools.handle());
        #[cfg(test)]
        let measurement_gate = Rc::new(std::cell::RefCell::default());
        let measurements = Rc::new(super::measurement::Visit {
            picker: picker.clone(),
            viewer: photo.clone(),
            writer: writer.clone(),
            services,
            #[cfg(test)]
            gate: measurement_gate.clone(),
        });
        Self {
            view,
            #[cfg(test)]
            picker,
            repair: super::repair::ManualRepair::new(photo, writer, tools.handle()),
            panel: super::photo_panel::PhotoPanel::new(layers, measurements.clone()),
            #[cfg(test)]
            measurement_gate,
            tools,
            crop: Default::default(),

            find_dust: Default::default(),

            selection_timing: None,
            return_notice: None,

            conversion: picks::Picks::new(measurements),
        }
    }
}

/// The document's selection authority. Browsing and RAW reinterpretation
/// replace the view and all its interactions together, even between UI passes.
pub(super) struct Photos {
    pub visit: RefCell<PhotoScope>,
    pub viewer: RefCell<super::viewer::Viewer>,
    pub writer: super::editing::session::Writer,
    pub measurements: super::measurement::Services,
    pub tools: super::tool::ToolHost,
    pub spatial: super::spatial::Service,
    pub sampling_inputs: super::source_sampling::SamplingInputs,
    pub photo_analysis: super::photo_analysis::Analysis,
    pub viewer_mode: std::cell::Cell<super::viewer_ui::Mode>,
    pub inspector_tab: std::cell::Cell<super::ui::InspectorTab>,
    pub canvas_frame: RefCell<super::canvas::Frame>,
}

impl Photos {
    pub(super) fn enter_tool_view(&self) {
        self.viewer_mode.set(super::viewer_ui::Mode::Photo);
        self.canvas_frame.take();
    }

    pub(super) fn end_tool(&self) {
        self.tools.end();
        self.canvas_frame.take();
    }

    pub(super) fn replace(&self, view: PhotoView) {
        let next = PhotoScope::new(
            &self.tools,
            view,
            self.writer.clone(),
            self.measurements.clone(),
        );
        self.canvas_frame.take();
        self.visit.replace(next);
    }

    pub(super) fn reset(&self, source: Option<super::SourceId>) {
        let preview = self.visit.borrow().view.fresh_preview();
        let view = self.viewer.borrow_mut().visit(source, preview);
        self.replace(view);
    }

    pub(super) fn retain_source_evidence(&self) {
        if let Ok(accepted) = self.writer.reader().accepted() {
            self.sampling_inputs.retain(&accepted);
            self.photo_analysis.retain(&accepted);
        }
    }

    pub(super) fn retire_input_mode(&self, cx: &super::context::Context<'_>) {
        if self.spatial.cancel() {
            cx.status(super::spatial::CANCELLED);
        }
        self.tools.end();
    }
}

impl DocumentScope {
    pub(super) fn selected_id(&self) -> Option<super::SourceId> {
        self.view().id()
    }

    pub(super) fn view(&self) -> Ref<'_, PhotoView> {
        Ref::map(self.visit(), |visit| &visit.view)
    }

    pub(super) fn visit(&self) -> Ref<'_, PhotoScope> {
        self.photos.visit.borrow()
    }

    pub(super) fn visit_mut(&self) -> RefMut<'_, PhotoScope> {
        self.photos.visit.borrow_mut()
    }

    pub(super) fn reset_view(&self, id: Option<super::SourceId>) {
        self.photos.reset(id);
    }
}

impl Editor {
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
        let viewport = self.document.view().viewport();
        // Temporary reference views retire gestures, not the selected layer's identity.
        let selection = (self.document.view().id() == source)
            .then(|| self.document.visit().panel.layers.target());

        self.begin_visit(source);
        self.document.view().set_viewport(viewport);
        if let Some(target) = selection {
            self.select_adjustment_layer(target);
        }
    }

    pub(super) fn begin_visit(&mut self, source: Option<super::SourceId>) {
        self.document.reset_view(source);
    }
}
