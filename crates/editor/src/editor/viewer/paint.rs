//! A request describes what to paint now. Explicit tool requests do not change
//! how the user normally views the photograph.
use super::{PaintStage, PhotoHandle, PhotoView};
use crate::{
    Error,
    application::Executor,
    canvas::Canvas,
    image_recipe::ImageRecipe,
    photographic::parameters::ProcessingParameters,
    processing::InputSettings,
    raw::{SourcePreview, SourceWhiteBalance},
    rendering::preview::{PaintedFrame, PhotographRequest},
    viewport::ImageView,
};
use std::sync::Arc;

#[derive(Clone, Copy, Default)]
pub(in crate::editor) struct SourceViewing {
    pub exposure: f64,
    pub white_balance: SourceWhiteBalance,
}

impl SourceViewing {
    pub(in crate::editor) fn parameters(
        self,
        input: &InputSettings,
        preview: SourcePreview,
    ) -> Result<ProcessingParameters, Error> {
        let transform = if input.is_negative() {
            preview.transform(self.white_balance)
        } else {
            glam::DMat3::IDENTITY
        };
        ProcessingParameters::source_preview(self.exposure, transform)
    }
}

#[derive(Clone, Default)]
pub(in crate::editor) struct ViewingSettings(std::rc::Rc<std::cell::Cell<SourceViewing>>);

impl ViewingSettings {
    pub(in crate::editor) fn get(&self) -> SourceViewing {
        self.0.get()
    }

    fn set(&self, viewing: SourceViewing) {
        self.0.set(viewing);
    }
}

impl super::Viewer {
    pub(in crate::editor) fn settings(&self) -> ViewingSettings {
        self.shared.viewing.clone()
    }
}

impl PhotoView {
    pub(in crate::editor) fn showing_source(&self) -> bool {
        self.0.shared.source.get()
    }

    pub(in crate::editor) fn set_source(&self, source: bool) {
        self.0.shared.source.set(source);
    }

    pub(in crate::editor) fn viewing(&self) -> SourceViewing {
        self.0.shared.viewing.get()
    }

    pub(in crate::editor) fn set_viewing(&self, viewing: SourceViewing) {
        self.0.shared.viewing.set(viewing);
    }

    #[cfg(test)]
    pub(in crate::editor) fn set_source_exposure(&self, exposure: f64) {
        self.set_viewing(SourceViewing {
            exposure,
            ..self.viewing()
        });
    }

    #[cfg(test)]
    pub(in crate::editor) fn set_source_white_balance(&self, white_balance: SourceWhiteBalance) {
        self.set_viewing(SourceViewing {
            white_balance,
            ..self.viewing()
        });
    }

    pub(in crate::editor) fn observe_paint(
        &self,
        callback: Option<impl Fn(PaintStage) + Send + Sync + 'static>,
    ) {
        self.0.visit.borrow_mut().on_paint = callback.map(|f| Arc::new(f) as _);
    }
}

impl PhotoHandle {
    pub(in crate::editor) fn showing_source(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|state| state.shared.source.get())
    }

    pub(in crate::editor) fn set_source(&self, source: bool) {
        if let Some(state) = self.0.upgrade() {
            PhotoView(state).set_source(source);
        }
    }

    pub(in crate::editor) fn request(&self) -> Result<PhotographRequest, Error> {
        self.request_with(|| self.photograph())
    }

    fn request_with(
        &self,
        positive: impl FnOnce() -> Result<ImageRecipe, Error>,
    ) -> Result<PhotographRequest, Error> {
        if self.showing_source() {
            self.source_request()
        } else {
            positive().map(|recipe| PhotographRequest::Recipe(Arc::new(recipe)))
        }
    }

    pub(in crate::editor) fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        executor: &Executor<'_>,
    ) -> Option<PaintedFrame> {
        self.paint_request(canvas, view, self.request(), executor)
    }

    pub(in crate::editor) fn paint_source(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        executor: &Executor<'_>,
    ) -> Option<PaintedFrame> {
        self.submit(
            canvas,
            view,
            executor,
            "Source inspection",
            self.source_request(),
        )
    }

    fn source_request(&self) -> Result<PhotographRequest, Error> {
        let state = self.0.upgrade().ok_or(Error::Cancelled)?;
        let (input, preview) = self.inspection_input()?;
        let parameters = state.shared.viewing.get().parameters(&input, preview)?;
        let request = PhotographRequest::inspection(parameters)?;
        let map = input
            .flat_field()
            .filter(|settings| !state.shared.correction.failed(settings));
        Ok(request.with_inspection_correction(map.map(|settings| settings.map.clone())))
    }

    /// A tool's photographic preview replaces only the positive, never source inspection.
    pub(in crate::editor) fn paint_with_positive(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        positive: impl FnOnce() -> Result<ImageRecipe, Error>,
        executor: &Executor<'_>,
    ) -> Option<PaintedFrame> {
        self.paint_request(canvas, view, self.request_with(positive), executor)
    }

    pub(in crate::editor) fn paint_request(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        request: Result<PhotographRequest, Error>,
        executor: &Executor<'_>,
    ) -> Option<PaintedFrame> {
        let source = match &request {
            Ok(request) => request.is_inspection(),
            Err(_) => self.0.upgrade()?.shared.source.get(),
        };
        let subject = if source {
            "Source inspection"
        } else {
            "Positive preview"
        };
        self.submit(canvas, view, executor, subject, request)
    }

    fn submit(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        executor: &Executor<'_>,
        subject: &str,
        request: Result<PhotographRequest, Error>,
    ) -> Option<PaintedFrame> {
        let viewer = PhotoView(self.0.upgrade()?);
        let result = request
            .inspect_err(|_| viewer.clear())
            .and_then(|capture| viewer.image(canvas, view, capture, executor));
        match result {
            Ok(Some(drawable)) => {
                let observer = viewer.0.visit.borrow().on_paint.clone();
                drawable.paint(canvas, observer)
            }
            Ok(None) => {
                if view.visible().is_positive() {
                    canvas.ui.label(if viewer.updating(false) {
                        "Loading preview…"
                    } else {
                        "Preview unavailable"
                    });
                }
                None
            }
            Err(error) => {
                canvas
                    .ui
                    .new_child(
                        egui::UiBuilder::new()
                            .max_rect(view.layout.canvas)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    )
                    .label(format!("{subject} unavailable: {error}"));
                None
            }
        }
    }
}
