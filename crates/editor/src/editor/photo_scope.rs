use super::{Editor, document_scope::DocumentScope, viewer::PhotoView};
use std::rc::Rc;

#[cfg(test)]
mod tests;

/// The photograph and all workspace interactions that retire on departure.
pub(super) struct PhotoScope {
    view: PhotoView,
    pub panel: super::photo_panel::PhotoPanel,
    pub tools: super::tool::ToolHost,
    pub crop: super::crop_editor::ManualCrop,
    pub repair: super::repair::ManualRepair,
    pub find_dust: super::tool::Installation,

    pub selection_timing: Option<std::sync::Arc<super::SelectionTiming>>,

    pub return_notice: Option<String>,
    pub picker: Rc<super::picking::Picker>,

    pub balance: Rc<super::white_balance::WhiteBalance>,
    #[cfg(test)]
    pub measurement_gate: Rc<std::cell::RefCell<Option<super::measurement::testing::Gate>>>,
    pub conversion: super::conversion_ui::Picks,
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
        let balance = Rc::new(super::white_balance::WhiteBalance {
            picker: picker.clone(),
            viewer: photo.clone(),
            writer: writer.clone(),
            services,
            #[cfg(test)]
            gate: measurement_gate.clone(),
        });
        Self {
            view,
            picker,
            repair: super::repair::ManualRepair::new(photo, writer, tools.handle()),
            panel: super::photo_panel::PhotoPanel::new(layers, balance.clone()),
            #[cfg(test)]
            measurement_gate,
            balance,
            tools,
            crop: Default::default(),

            find_dust: Default::default(),

            selection_timing: None,
            return_notice: None,

            conversion: Default::default(),
        }
    }
}

impl DocumentScope {
    pub(super) fn view(&self) -> &PhotoView {
        &self.visit.view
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
        let visit = &self.document.visit;
        let viewport = self.document.view().viewport();
        // Temporary reference views retire gestures, not the selected layer's identity.
        let selection = (self.document.view().id() == source).then(|| visit.panel.layers.target());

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
