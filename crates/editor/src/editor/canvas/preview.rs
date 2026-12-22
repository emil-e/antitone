//! Preview production for one photograph. The caller supplies live edits as a
//! photographic snapshot and chooses placement independently of image readiness.
use super::fallback;
use super::interactive::{Demand, WorkingView};
use super::preview_frame;
use crate::{
    Error,
    application::{Executor, Task},
    canvas::{Canvas, Destination},
    paint::ImagePaint,
    rendering::{
        OutputTarget,
        preview::{
            GpuProxy, PaintedFrame, PhotographRequest, Presentation, PreviewRenderer,
            ViewCompositor,
        },
    },
    scan::{CameraPixels, DevelopedSource},
    viewport::ImageView,
};
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// A cached upload may be available before native acquisition finishes.
pub(in crate::editor) struct Pixels<'a> {
    pub native: Option<&'a Arc<DevelopedSource>>,
    pub cached: Option<&'a GpuProxy>,
}

/// Shared GPU and window resources. Previews own their calculations, not the
/// window's current colour transform or choice of output target.
pub(in crate::editor) struct Display {
    pub renderer: Option<Arc<PreviewRenderer>>,
    pub presentation: Result<Presentation, Error>,
    compositor: Option<Arc<ViewCompositor>>,
    effective_target: Option<OutputTarget>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            renderer: None,
            compositor: None,
            presentation: Err(Error::Gpu("viewer presentation not initialized".into())),
            effective_target: None,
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
            effective_target: None,
        }
    }

    pub(in crate::editor) fn photo_preview(&self) -> PhotoPreview {
        PhotoPreview {
            working: WorkingView::with_resources(self.renderer.clone(), self.compositor.clone()),
            presentation: self.presentation.clone(),
            fallback: Default::default(),
            proxy: None,
            #[cfg(test)]
            proxy_gate: None,
        }
    }

    pub(in crate::editor) fn set_output(&mut self, target: OutputTarget, transform: glam::DMat3) {
        self.effective_target = Some(target);
        if let Ok(presentation) = &mut self.presentation {
            presentation.set_composite(transform);
        }
    }

    pub(in crate::editor) fn target(&self, requested: OutputTarget) -> OutputTarget {
        self.effective_target.unwrap_or(requested)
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

/// A ready visit can still draw a reduced preview derived from its native pixels.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::editor) enum PaintStage {
    CachedProxy,
    Ready,
}

/// A drawable for this pass. The caller can instrument the actual paint callback
/// without changing which frame and texture mapping the preview selected.
pub(in crate::editor) struct Drawable {
    image: ImagePaint,
    draw: egui::Rect,
    pub stage: PaintStage,
}

impl Drawable {
    pub(in crate::editor) fn paint(
        self,
        canvas: &Canvas<'_>,
        observer: Option<Arc<dyn Fn(PaintStage) + Send + Sync>>,
    ) -> Option<PaintedFrame> {
        let ppp = canvas.ui.ctx().pixels_per_point();
        let size =
            [self.draw.width(), self.draw.height()].map(|v| (v * ppp).round().max(1.) as u32);
        let displayed = self.image.displayed(size);
        let image = match observer {
            Some(observer) => self.image.on_paint(move || observer(self.stage)),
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
    proxy: Option<Task<Result<GpuProxy, Error>>>,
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

    pub(in crate::editor) fn developed_proxy(&self) -> Option<&GpuProxy> {
        self.proxy.as_ref()?.get()?.as_ref().ok()
    }

    pub(in crate::editor) fn proxy_error(&self) -> Option<&Error> {
        self.proxy.as_ref()?.get()?.as_ref().err()
    }

    pub(in crate::editor) fn set_proxy(&mut self, proxy: GpuProxy) {
        self.proxy = Some(Task::completed(Ok(proxy)));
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

    pub(in crate::editor) async fn upload(
        renderer: Arc<PreviewRenderer>,
        pixels: Arc<CameraPixels>,
        area: [u32; 4],
    ) -> Result<GpuProxy, Error> {
        crate::background::run(move |stop| {
            if stop.is_cancelled() {
                return Err(Error::Cancelled);
            }
            renderer.camera_proxy(&pixels, area)
        })
        .await
        .map_err(|_| Error::Gpu("Canvas proxy worker panicked".into()))?
    }

    pub(in crate::editor) fn prepare_proxy<'scope>(
        &mut self,
        area: [u32; 4],
        samples: impl Future<Output = Result<Arc<CameraPixels>, Error>> + 'scope,
        executor: &Executor<'scope>,
    ) {
        let Some(renderer) = self.working.renderer.clone() else {
            return;
        };
        #[cfg(test)]
        let gate = self.proxy_gate.take();
        let repaint = executor.clone();
        self.proxy = executor.spawn(async move {
            let result = async {
                #[cfg(test)]
                if let Some(gate) = gate {
                    gate.await.map_err(|_| Error::Cancelled)??;
                }
                Self::upload(renderer, samples.await?, area).await
            }
            .await;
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
    ) -> Result<Option<Drawable>, Error> {
        let context = canvas.ui.ctx();
        let pixels_per_point = context.pixels_per_point();

        let Some((physical_frame, fit_output, draw)) = view.working_rasters(pixels_per_point)
        else {
            return Ok(None);
        };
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
            return Ok(Some(Drawable {
                image,
                draw,
                stage: PaintStage::Ready,
            }));
        }
        let proxy = pixels.cached.or_else(|| self.developed_proxy());
        let Some(proxy) = proxy else { return Ok(None) };
        let demand = fallback::Demand {
            proxy: proxy.clone(),
            frame: preview_frame(view.composition, proxy.size())?,
            capture,
            target,
        };
        let image = self.preview_paint(demand, view, draw, context, executor);
        Ok(image.map(|image| Drawable {
            image,
            draw,
            stage: if pixels.cached.is_some() {
                PaintStage::CachedProxy
            } else {
                PaintStage::Ready
            },
        }))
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
