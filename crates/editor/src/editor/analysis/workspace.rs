//! Workspace presentation around the document's Analyze operation.
use super::{Analyze, Event, Inputs, Mode};
use crate::editor::{context::Context, photo_scope::Photos, ui};
use std::rc::Rc;

impl Analyze {
    pub(in crate::editor) fn request(
        self: &Rc<Self>,
        mode: Mode,
        photos: &Rc<Photos>,
        cx: &Context<'_>,
    ) {
        if let Some(event) = self.start(
            mode,
            photos.analysis_inputs(),
            cx,
            photos.analysis_presentation(),
        ) {
            photos.analysis_event(event);
        }
    }
}

impl Photos {
    pub(in crate::editor) fn analysis_inputs(&self) -> Inputs {
        let services = self.measurements.current();
        Inputs {
            regions: self.spatial.handle(services.sources.clone()),
            photo_analysis: self.photo_analysis.access(),
            correction: services.correction,
            sources: services.sources,
            sampling_inputs: self.sampling_inputs.access(),
            gpu: services.gpu,
        }
    }

    pub(super) fn analysis_presentation(self: &Rc<Self>) -> impl Fn(Event) + Clone + use<> {
        let owner = Rc::downgrade(self);
        move |event| {
            if let Some(photos) = owner.upgrade() {
                photos.analysis_event(event);
            }
        }
    }

    pub(super) fn analysis_event(&self, event: Event) {
        match event {
            Event::Started => self.enter_tool_view(),
            Event::Reviewing => self.inspector_tab.set(ui::InspectorTab::Conversion),
            Event::Finished { accepted } => {
                self.canvas_frame.take();
                if accepted {
                    self.visit.borrow().view.set_source(false);
                }
            }
        }
    }
}

#[cfg(test)]
impl crate::editor::Editor {
    pub(in crate::editor) fn request_analysis(&self, cx: &crate::application::UiContext<'_, Self>) {
        self.document
            ._analysis
            .request(Mode::Automatic, &self.document.photos, &self.context(cx));
    }

    pub(in crate::editor) fn request_manual_analysis(
        &self,
        cx: &crate::application::UiContext<'_, Self>,
    ) {
        self.document
            ._analysis
            .request(Mode::Manual, &self.document.photos, &self.context(cx));
    }

    pub(in crate::editor) fn analysis_inputs(&self) -> Inputs {
        self.document.photos.analysis_inputs()
    }
}
