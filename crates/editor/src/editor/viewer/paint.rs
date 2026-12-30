//! A request describes what to paint now. Explicit tool requests do not change
//! how the user normally views the photograph.
use super::{PhotoHandle, PhotoView};
use crate::{
    Error,
    application::Executor,
    canvas::Canvas,
    editor::canvas::View,
    image_recipe::ImageRecipe,
    photographic::parameters::ProcessingParameters,
    processing::InputSettings,
    raw::{SourcePreview, SourceWhiteBalance},
    rendering::preview::PhotographRequest,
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
        let white = if input.is_negative() {
            self.white_balance
        } else {
            SourceWhiteBalance::AsShot
        };
        ProcessingParameters::source_preview(self.exposure, preview.transform(white))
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
    ) -> View {
        self.paint_request(canvas, view, self.request(), executor)
    }

    pub(in crate::editor) fn paint_source(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        executor: &Executor<'_>,
    ) -> View {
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
    ) -> View {
        self.paint_request(canvas, view, self.request_with(positive), executor)
    }

    pub(in crate::editor) fn paint_request(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        request: Result<PhotographRequest, Error>,
        executor: &Executor<'_>,
    ) -> View {
        let source = match &request {
            Ok(request) => request.is_inspection(),
            Err(_) => self.showing_source(),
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
    ) -> View {
        let Some(state) = self.0.upgrade() else {
            return View::default();
        };
        let viewer = PhotoView(state);
        let result = request
            .inspect_err(|_| viewer.clear())
            .and_then(|capture| viewer.image(canvas, view, capture, executor));
        let image = match result {
            Ok(image) => image,
            Err(error) => {
                canvas
                    .ui
                    .new_child(
                        egui::UiBuilder::new()
                            .max_rect(view.layout.canvas)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    )
                    .label(format!("{subject} unavailable: {error}"));
                return View::default();
            }
        };
        let displayed = if let Some(drawable) = image.drawable {
            drawable.paint(canvas, viewer.selection_timing())
        } else {
            if view.visible().is_positive() {
                canvas.ui.label(if viewer.updating(false) {
                    "Loading preview…"
                } else {
                    "Preview unavailable"
                });
            }
            None
        };
        View {
            requested: image.requested,
            displayed,
        }
    }
}
