use crate::editor::{Editor, Ready, Viewport, original_view::OriginalView};
use crate::{
    Error,
    application::UiContext,
    frame_raster::FrameRaster,
    photographic::stages::flat_field::GpuFlatField,
    rendering::OutputTarget,
    rendering::preview::{
        DisplayFrame, GpuProxy, PhotographRequest, PreparedProxyFrame, ViewKernels,
    },
};
use futures_util::FutureExt;
use std::sync::Arc;

pub(in crate::editor) struct PreviewDemand {
    pub proxy: GpuProxy,
    pub frame: FrameRaster,
    pub capture: PhotographRequest,
    pub field: Option<Arc<GpuFlatField>>,
    pub target: OutputTarget,
}

impl PreviewDemand {
    fn matches(&self, other: &Self) -> bool {
        self.proxy.same_source(&other.proxy)
            && self.frame == other.frame
            && self.capture == other.capture
            && self.field.as_ref().map(|field| field.field())
                == other.field.as_ref().map(|field| field.field())
            && self.target == other.target
    }
}

/// The fallback owns only its current request. Replacing it drops any pending production wait.
#[derive(Default)]
pub(in crate::editor) struct Preview {
    current: Option<(PreviewDemand, PreviewState)>,
    #[cfg(test)]
    defer_delivery: bool,
}

enum PreviewState {
    Pending(async_executor::Task<Result<Option<PreparedProxyFrame>, Error>>),
    Ready(Arc<DisplayFrame>),
    Unavailable,
    Failed(Error),
}

impl Preview {
    pub fn clear(&mut self) {
        self.current = None;
    }

    pub fn pending(&self) -> bool {
        matches!(&self.current, Some((_, PreviewState::Pending(_))))
    }

    pub fn rendered(&self) -> Option<&Arc<DisplayFrame>> {
        match &self.current {
            Some((_, PreviewState::Ready(view))) => Some(view),
            _ => None,
        }
    }

    pub fn error(&self) -> Option<&Error> {
        match &self.current {
            Some((_, PreviewState::Failed(error))) => Some(error),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn demand(&self) -> Option<&PreviewDemand> {
        self.current.as_ref().map(|(demand, _)| demand)
    }

    #[cfg(test)]
    pub fn defer_next_delivery(&mut self) {
        self.defer_delivery = true;
    }

    pub fn render(
        &mut self,
        demand: PreviewDemand,
        kernels: Option<Arc<ViewKernels>>,
        gpu: &crate::gpu::submission::Queue,
        context: &egui::Context,
        cx: &UiContext<'_, Editor>,
    ) -> Option<Arc<DisplayFrame>> {
        if !self
            .current
            .as_ref()
            .is_some_and(|(current, _)| current.matches(&demand))
        {
            self.clear();
        }
        if kernels.is_none() && self.pending() {
            self.clear();
        }
        if self.current.is_none() {
            let kernels = kernels?;
            let result = Self::start(
                &demand,
                kernels,
                gpu,
                context,
                cx,
                #[cfg(test)]
                std::mem::take(&mut self.defer_delivery),
            );
            let state = PreviewState::settle(result, context);
            self.current = Some((demand, state));
        }
        if let Some((_, state)) = &mut self.current
            && let PreviewState::Pending(task) = state
            && task.is_finished()
        {
            let result = task.now_or_never().expect("finished proxy production");
            let result = result.and_then(|image| match image {
                Some(image) => image.display().map(PreviewState::Ready),
                None => Ok(PreviewState::Unavailable),
            });
            *state = PreviewState::settle(result, context);
        }
        self.rendered().cloned()
    }

    fn start(
        demand: &PreviewDemand,
        kernels: Arc<ViewKernels>,
        queue: &crate::gpu::submission::Queue,
        context: &egui::Context,
        cx: &UiContext<'_, Editor>,
        #[cfg(test)] defer_delivery: bool,
    ) -> Result<PreviewState, Error> {
        let request = demand.proxy.request_frame(
            kernels,
            demand.frame,
            demand.capture.clone(),
            demand.field.clone(),
            demand.target,
        )?;
        let ready = request.ready();
        #[cfg(test)]
        let ready = ready.filter(|_| !defer_delivery);
        if let Some(frame) = ready {
            return frame.display().map(PreviewState::Ready);
        }

        let (queue, context) = (queue.clone(), context.clone());
        let task = cx.spawn(move |_| async move {
            let result = request.produce(&queue).await;
            context.request_repaint();
            result
        });
        Ok(task.map_or(PreviewState::Unavailable, PreviewState::Pending))
    }
}

impl PreviewState {
    fn settle(result: Result<Self, Error>, context: &egui::Context) -> Self {
        result.unwrap_or_else(|error| {
            log::warn!(error = error.to_string(); "proxy_preview_failed");
            context.request_repaint();
            Self::Failed(error)
        })
    }
}

/// Image and interaction state selected by the shared canvas and viewer controls.
#[derive(Default)]
pub(in crate::editor) struct CanvasView {
    pub viewport: Viewport,
    pub(in crate::editor) input: CanvasInput,
}

#[derive(Default)]
pub(in crate::editor) struct CanvasInput {
    pub ready: Option<Ready>,
    pub last_layout: Option<(crate::viewport::CanvasLayout, f32)>,
    pub preview: Preview,
    pub selection_timing: Option<Arc<crate::editor::SelectionTiming>>,
    pub original: OriginalView,
}

impl std::ops::Deref for CanvasView {
    type Target = CanvasInput;
    fn deref(&self) -> &Self::Target {
        &self.input
    }
}
impl std::ops::DerefMut for CanvasView {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.input
    }
}

impl Editor {
    pub(in crate::editor) fn active_canvas(&self) -> &CanvasView {
        &self.document.visit.canvas
    }

    pub(in crate::editor) fn active_canvas_mut(&mut self) -> &mut CanvasView {
        &mut self.document.visit.canvas
    }

    /// Fit the photograph's view, not the viewport of a temporary tool.
    pub(in crate::editor) fn fit_photo_view(&mut self) {
        self.active_canvas_mut().viewport.fit();
    }

    pub(in crate::editor) fn canvas_inspection(&self) -> bool {
        self.document.source
    }
}
