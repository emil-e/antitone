//! Preview production for one photograph. The caller supplies live edits as a
//! photographic snapshot and chooses placement independently of image readiness.
use super::{
    ImageRequest, View, draw_size, fallback,
    interactive::{Demand, WorkingView},
    preview_frame,
};
use crate::{
    Error,
    application::{Executor, Task},
    canvas::{Canvas, Destination},
    geometry::TextureMapping,
    paint::ImagePaint,
    rendering::{
        OutputTarget,
        preview::{
            GpuCaptureProxy, PaintedFrame, PhotographRequest, Presentation, PreviewRenderer,
            ViewCompositor,
        },
    },
    source_recipe::LoadedSource,
    viewport::ImageView,
};
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// A cached upload may be available before native acquisition finishes.
pub(in crate::editor) struct Pixels<'a> {
    pub native: Option<&'a Arc<LoadedSource>>,
    pub cached: Option<&'a Arc<GpuCaptureProxy>>,
}

/// Shared GPU and window resources. Previews own their calculations, not the
/// window's current colour transform or choice of output target.
pub(in crate::editor) struct Display {
    pub renderer: Option<Arc<PreviewRenderer>>,
    pub presentation: Result<Presentation, Error>,
    compositor: Option<Arc<ViewCompositor>>,
    pub output: DisplayTarget,
}

/// The window may select a different output than the project requests.
/// Asynchronous renders need to observe that selection between paints.
#[derive(Clone, Default)]
pub(in crate::editor) struct DisplayTarget(std::rc::Rc<std::cell::Cell<Option<OutputTarget>>>);

impl DisplayTarget {
    pub(in crate::editor) fn resolve(&self, requested: OutputTarget) -> OutputTarget {
        self.0.get().unwrap_or(requested)
    }
}

impl Default for Display {
    fn default() -> Self {
        Self {
            renderer: None,
            compositor: None,
            presentation: Err(Error::Gpu("viewer presentation not initialized".into())),
            output: Default::default(),
        }
    }
}

// Compile once per display, outside painting. Without blending, navigation
// can still show the covering image.
pub(super) fn compositor(renderer: &PreviewRenderer) -> Option<Arc<ViewCompositor>> {
    pollster::block_on(ViewCompositor::new(renderer.evaluation().device()))
        .map_err(|error| log::warn!(error = error.to_string().as_str(); "navigation_compositor_unavailable"))
        .ok()
}

impl Display {
    pub(in crate::editor) fn new(renderer: Arc<PreviewRenderer>) -> Self {
        Self {
            presentation: pollster::block_on(Presentation::new(renderer.evaluation().device())),
            compositor: compositor(&renderer),
            renderer: Some(renderer),
            output: Default::default(),
        }
    }

    pub(in crate::editor) fn photo_preview(&self) -> PhotoPreview {
        PhotoPreview {
            working: WorkingView::with_resources(self.renderer.clone(), self.compositor.clone()),
            presentation: self.presentation.clone(),
            fallback: Default::default(),
            proxy: None,
            timing: None,
            #[cfg(test)]
            proxy_gate: None,
        }
    }

    pub(in crate::editor) fn set_output(&mut self, target: OutputTarget, transform: glam::DMat3) {
        self.output.0.set(Some(target));
        if let Ok(presentation) = &mut self.presentation {
            presentation.set_composite(transform);
        }
    }

    pub(in crate::editor) fn target(&self, requested: OutputTarget) -> OutputTarget {
        self.output.resolve(requested)
    }

    pub(in crate::editor) fn destination(&self, requested: OutputTarget) -> Destination {
        Destination {
            target: self.target(requested),
            linear_srgb_to_composite: self
                .presentation
                .as_ref()
                .map_or(glam::DMat3::IDENTITY, Presentation::composite),
        }
    }
}

/// A ready visit can still draw a reduced preview if a cache hit arrives late.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::editor) enum PaintStage {
    CachedProxy,
    Ready,
}

#[derive(Default)]
pub(in crate::editor) struct Preview {
    pub requested: Option<ImageRequest>,
    pub drawable: Option<Drawable>,
}

/// A drawable for this pass. The caller can instrument the actual paint callback
/// without changing which frame and texture mapping the preview selected.
pub(in crate::editor) struct Drawable {
    image: ImagePaint,
    draw: egui::Rect,
    visible: [u32; 2],
    pub stage: PaintStage,
}

impl Drawable {
    pub(in crate::editor) fn paint(
        self,
        canvas: &Canvas<'_>,
        observer: Option<Arc<crate::editor::SelectionTiming>>,
    ) -> Option<PaintedFrame> {
        let displayed = self.image.displayed(self.visible);
        let image = match observer {
            Some(observer) => self.image.on_paint(move || observer.painted(self.stage)),
            None => self.image,
        };
        canvas
            .painter()
            .add(egui_wgpu::Callback::new_paint_callback(self.draw, image));
        displayed
    }
}

pub(in crate::editor) struct PhotoPreview {
    pub(in crate::editor) presentation: Result<Presentation, Error>,
    pub working: WorkingView,
    pub fallback: fallback::Preview,
    pub timing: Option<Arc<crate::editor::SelectionTiming>>,
    proxy: Option<Task<Result<Option<Arc<GpuCaptureProxy>>, Error>>>,
    #[cfg(test)]
    pub proxy_gate: Option<futures_channel::oneshot::Receiver<Result<(), Error>>>,
}

impl Default for PhotoPreview {
    fn default() -> Self {
        Display::default().photo_preview()
    }
}

impl PhotoPreview {
    pub(in crate::editor) fn renderer(&self) -> Option<Arc<PreviewRenderer>> {
        self.working.renderer.clone()
    }

    pub(in crate::editor) fn for_visit(&self) -> Self {
        Self {
            working: self.working.for_visit(),
            presentation: self.presentation.clone(),
            fallback: Default::default(),
            proxy: None,
            timing: None,
            #[cfg(test)]
            proxy_gate: None,
        }
    }

    /// Withdraw display demand without discarding the acquired camera proxy.
    pub(in crate::editor) fn clear(&mut self) {
        self.working.clear();
        self.fallback.clear();
    }

    pub(in crate::editor) fn revision(&self) -> Option<u64> {
        self.working.revision()
    }

    pub(in crate::editor) fn preparing_proxy(&self) -> bool {
        self.proxy.as_ref().is_some_and(|task| task.get().is_none())
    }

    pub(in crate::editor) fn developed_proxy(&self) -> Option<&Arc<GpuCaptureProxy>> {
        self.proxy.as_ref()?.get()?.as_ref().ok()?.as_ref()
    }

    pub(in crate::editor) fn proxy_error(&self) -> Option<&Error> {
        self.proxy.as_ref()?.get()?.as_ref().err()
    }

    pub(in crate::editor) fn set_proxy(&mut self, proxy: Arc<GpuCaptureProxy>) {
        self.proxy = Some(Task::completed(Ok(Some(proxy))));
    }

    pub(in crate::editor) fn updating(&self, displayed: bool) -> bool {
        (!displayed && self.preparing_proxy())
            || (self.working.error().is_none()
                && (self.working.updating || self.fallback.pending()))
    }

    pub(in crate::editor) fn failure(&self, displayed: bool) -> Option<&Error> {
        if let Some(error) = self.working.error() {
            return Some(error);
        }
        // An optional fallback failure doesn't fail the primary view still being produced.
        if self.working.updating {
            return None;
        }
        self.fallback
            .error()
            .or(self.proxy_error().filter(|_| !displayed))
    }

    pub(in crate::editor) fn prepare_proxy<'scope>(
        &mut self,
        upload: impl Future<Output = Result<Option<Arc<GpuCaptureProxy>>, Error>> + 'scope,
        executor: &Executor<'scope>,
    ) {
        #[cfg(test)]
        let upload = {
            let gate = self.proxy_gate.take();
            async move {
                if let Some(gate) = gate {
                    gate.await.map_err(|_| Error::Cancelled)??;
                }
                upload.await
            }
        };
        let repaint = executor.clone();
        self.proxy = executor.spawn(async move {
            let result = upload.await;
            repaint.request_repaint();
            result
        });
    }

    /// Request the current snapshot and return the best available image for this view.
    pub(in crate::editor) fn image(
        &mut self,
        canvas: &Canvas<'_>,
        view: ImageView,
        pixels: Pixels<'_>,
        capture: PhotographRequest,
        executor: &Executor<'_>,
    ) -> Result<Preview, Error> {
        let context = canvas.ui.ctx();
        let pixels_per_point = context.pixels_per_point();

        let Some((physical_frame, fit_output, draw)) = view.working_rasters(pixels_per_point)
        else {
            return Ok(Preview::default());
        };
        let visible = draw_size(draw, pixels_per_point);
        self.fallback.begin_canvas(context.cumulative_pass_nr());
        let target = canvas.destination.target;
        if let Ok(presentation) = &mut self.presentation {
            presentation.set_composite(canvas.destination.linear_srgb_to_composite);
        }
        let demand = pixels.native.map(|source| {
            Demand::new(
                source.clone(),
                physical_frame,
                fit_output,
                capture.clone(),
                target,
            )
        });
        let requested = demand.as_ref().map(|demand| {
            let mapping = if view.layout.composition == view.composition {
                TextureMapping::IDENTITY
            } else {
                view.mapping(draw, physical_frame)
            };
            ImageRequest::native(demand, mapping, visible)
        });
        let rendered = match self.working.show(demand, context, executor) {
            Ok(view) => view,
            Err(error @ Error::InvalidCalibration { .. }) => return Err(error),
            Err(error) => {
                self.working.presentation_failed(error);
                self.working.hold(target)
            }
        };

        let rendered = rendered.filter(|rendered| {
            // Do not show the comparison frame behind a picker using the accepted map.
            rendered.capture().correction_map().is_some() == capture.correction_map().is_some()
        });

        let preferred = rendered.and_then(|rendered| {
            let mapping = if view.layout.composition != view.composition {
                view.mapping(draw, rendered.frame())
            } else {
                rendered.mapping(physical_frame)
            };
            self.rendered_paint(rendered, mapping, context.clone())
        });

        if let Some(image) = preferred {
            self.fallback.retire_current();
            return Ok(Preview {
                requested,
                drawable: Some(Drawable {
                    image,
                    draw,
                    visible,
                    stage: PaintStage::Ready,
                }),
            });
        }
        let proxy = pixels.cached.or_else(|| self.developed_proxy());
        let Some(proxy) = proxy else {
            return Ok(Preview {
                requested,
                drawable: None,
            });
        };
        let demand = fallback::Demand {
            proxy: proxy.clone(),
            frame: preview_frame(view.composition, proxy.size())?,
            capture,
            target,
        };
        // A provisional draw does not supersede the requested native view.
        let requested = requested.unwrap_or_else(|| {
            ImageRequest::proxy(&demand, view.mapping(draw, demand.frame), visible)
        });
        let image = self.preview_paint(demand, view, draw, context, executor);
        Ok(Preview {
            requested: Some(requested),
            drawable: image.map(|image| Drawable {
                image,
                draw,
                visible,
                stage: if pixels.cached.is_some() {
                    PaintStage::CachedProxy
                } else {
                    PaintStage::Ready
                },
            }),
        })
    }

    pub(in crate::editor) fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        subject: &str,
        result: Result<Preview, Error>,
    ) -> View {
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
            drawable.paint(canvas, self.timing.clone())
        } else {
            if view.visible().is_positive() {
                canvas.ui.label(if self.updating(false) {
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

    fn rendered_paint(
        &mut self,
        rendered: Arc<crate::rendering::preview::DisplayFrame>,
        mapping: crate::geometry::TextureMapping,
        context: egui::Context,
    ) -> Option<ImagePaint> {
        let presentation = match &self.presentation {
            Ok(presentation) => presentation,
            Err(error) => {
                self.working.presentation_failed(error.clone());
                return None;
            }
        };
        let queue = self.working.queue()?.clone();
        match ImagePaint::display_frame(
            presentation,
            rendered.clone(),
            mapping,
            queue.clone(),
            context.clone(),
        ) {
            Ok(paint) => Some(paint),
            Err(error) => {
                self.working.presentation_failed(error);
                let retained = rendered.retained_mapping();
                ImagePaint::display_frame(presentation, rendered, retained, queue, context).ok()
            }
        }
    }

    pub(super) fn preview_paint(
        &mut self,
        demand: fallback::Demand,
        view: ImageView,
        draw: egui::Rect,
        context: &egui::Context,
        executor: &Executor<'_>,
    ) -> Option<ImagePaint> {
        let working = &self.working;
        let renderer = working
            .renderer
            .as_ref()
            .filter(|_| !matches!(working.error(), Some(Error::GpuOutOfMemory(_))))
            .cloned();
        let rendered = self.fallback.request_frame(demand, renderer, executor)?;
        let mapping = view.mapping(draw, rendered.frame());
        self.rendered_paint(rendered, mapping, context.clone())
    }
}
