use super::{Editor, conversion_ui::picks, document_scope::DocumentScope, viewer::PhotoView};
use std::rc::Rc;

#[cfg(test)]
mod tests;

/// The photograph and all workspace interactions that retire on departure.
pub(super) struct PhotoScope {
    view: PhotoView,
    pub canvas_frame: super::canvas::Frame,
    pub panel: super::photo_panel::PhotoPanel,
    pub tools: super::tool::ToolHost,
    pub crop: super::crop_editor::ManualCrop,
    pub repair: super::repair::ManualRepair,
    pub find_dust: super::tool::Installation,

    #[cfg(test)]
    pub picker: Rc<super::picking::Picker>,
    #[cfg(test)]
    pub measurement_gate: Rc<std::cell::RefCell<Option<super::measurement::testing::Gate>>>,
    pub conversion: picks::Picks,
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
            canvas_frame: Default::default(),
            #[cfg(test)]
            picker,
            repair: super::repair::ManualRepair::new(photo, writer, tools.handle()),
            panel: super::photo_panel::PhotoPanel::new(layers, measurements.clone()),
            #[cfg(test)]
            measurement_gate,
            tools,
            crop: Default::default(),

            find_dust: Default::default(),

            conversion: picks::Picks::new(measurements),
        }
    }
}

impl PhotoScope {
    pub(super) fn single_photo<'a>(
        &'a mut self,
        flat: &'a super::flat::FlatField,
        input: &'a super::workspace_input::WorkspaceInput,
    ) -> super::single_photo::SinglePhoto<'a> {
        super::single_photo::SinglePhoto {
            view: &self.view,
            frame: &mut self.canvas_frame,
            tools: &self.tools,
            flat,
            input,
        }
    }

    pub(super) fn view(&self) -> &PhotoView {
        &self.view
    }
}

impl DocumentScope {
    pub(super) fn view(&self) -> &PhotoView {
        self.viewer.view()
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
        let visit = &self.document.viewer.visit;
        let viewport = self.document.view().viewport();
        // Temporary reference views retire gestures, not the selected layer's identity.
        let selection = (self.document.view().id() == source).then(|| visit.panel.layers.target());

        self.begin_visit(source);
        self.document.view().set_viewport(viewport);
        if let Some(target) = selection {
            self.select_adjustment_layer(target);
        }
    }

    #[cfg(test)]
    pub(super) fn begin_visit(&mut self, source: Option<super::SourceId>) {
        self.document.viewer.reset(source);
    }
}
