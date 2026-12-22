//! Workspace presentation around the document's Analyze operation.
use super::{Event, Inputs, Mode};
use crate::{
    application::UiContext,
    editor::{Editor, ui},
};

impl Editor {
    pub(in crate::editor) fn request_analysis(&mut self, cx: &UiContext<'_, Self>) {
        self.start_analysis(Mode::Automatic, cx);
    }

    pub(in crate::editor) fn request_manual_analysis(&mut self, cx: &UiContext<'_, Self>) {
        self.start_analysis(Mode::Manual, cx);
    }

    fn start_analysis(&mut self, mode: Mode, cx: &UiContext<'_, Self>) {
        if let Some(event) = self.document.analysis.start(
            mode,
            self.analysis_inputs(),
            &self.context(cx),
            Self::analysis_presentation(cx),
        ) {
            self.analysis_event(event);
        }
    }

    pub(super) fn analysis_inputs(&self) -> Inputs {
        Inputs {
            regions: self.regions(),
            photo_analysis: self.document.photo_analysis.access(),
            correction: self.document.correction.handle(self.correction_cache()),
            sources: self.source_provider(),
            sampling_inputs: self.document.sampling_inputs.access(),
            gpu: self.gpu.clone(),
        }
    }

    pub(super) fn analysis_presentation<'s>(
        cx: &UiContext<'s, Self>,
    ) -> impl Fn(Event) + Clone + 's {
        let cx = cx.clone();
        move |event| {
            cx.update(|editor| editor.analysis_event(event));
        }
    }

    pub(super) fn analysis_event(&mut self, event: Event) {
        match event {
            Event::Started => self.enter_tool_view(),
            Event::Reviewing => self.inspector_tab = ui::InspectorTab::Conversion,
            Event::Finished { accepted } => {
                self.canvas_frame = Default::default();
                if accepted {
                    self.document.visit.adjustment_layers.reset();
                    self.document.view().set_source(false);
                }
            }
        }
    }
}
