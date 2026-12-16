use crate::editor::{Editor, NativePhoto, Viewport, original_view::OriginalView};
use crate::{
    Error,
    application::{Task, UiContext},
    frame_raster::FrameRaster,
    rendering::OutputTarget,
    rendering::preview::{
        DisplayFrame, GpuProxy, PhotographRequest, PreparedProxyFrame, ViewKernels,
    },
};
use futures_util::FutureExt;
use std::{panic::AssertUnwindSafe, sync::Arc};

#[cfg(test)]
use std::rc::Rc;

#[derive(Clone)]
pub(in crate::editor) struct PreviewDemand {
    pub proxy: GpuProxy,
    pub frame: FrameRaster,
    pub capture: PhotographRequest,
    pub target: OutputTarget,
}

impl PreviewDemand {
    fn matches(&self, other: &Self) -> bool {
        self.proxy.same_source(&other.proxy)
            && self.frame == other.frame
            && self.capture == other.capture
            && self.target == other.target
    }
}

/// The fallback owns only its current request. Replacing it drops any pending production wait.
#[derive(Default)]
pub(in crate::editor) struct Preview {
    current: Option<(PreviewDemand, Task<FrameOutcome>)>,
    #[cfg(test)]
    hold_delivery: Option<HeldDeliveryWait>,
}

type FrameOutcome = Result<Option<Arc<DisplayFrame>>, Error>;

#[cfg(test)]
enum Delivery {
    Complete,
    Panic,
}

#[cfg(test)]
struct HeldDeliveryWait {
    produced: Rc<std::cell::Cell<bool>>,
    release: futures_channel::oneshot::Receiver<Delivery>,
}

#[cfg(test)]
pub(in crate::editor) struct HeldDelivery {
    produced: Rc<std::cell::Cell<bool>>,
    release: futures_channel::oneshot::Sender<Delivery>,
}

#[cfg(test)]
impl HeldDelivery {
    pub fn produced(&self) -> bool {
        self.produced.get()
    }

    pub fn release(self) -> bool {
        self.release.send(Delivery::Complete).is_ok()
    }

    pub fn panic_on_release(self) -> bool {
        self.release.send(Delivery::Panic).is_ok()
    }
}

impl Preview {
    pub fn clear(&mut self) {
        self.current = None;
    }

    pub fn pending(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|(_, task)| task.get().is_none())
    }

    fn outcome(&self) -> Option<&FrameOutcome> {
        let (_, task) = self.current.as_ref()?;
        task.get()
    }

    pub fn rendered(&self) -> Option<&Arc<DisplayFrame>> {
        self.outcome()?.as_ref().ok()?.as_ref()
    }

    pub fn error(&self) -> Option<&Error> {
        self.outcome()?.as_ref().err()
    }

    #[cfg(test)]
    pub fn demand(&self) -> Option<&PreviewDemand> {
        self.current.as_ref().map(|(demand, _)| demand)
    }

    #[cfg(test)]
    pub fn hold_next_delivery(&mut self) -> HeldDelivery {
        let produced = Rc::new(std::cell::Cell::new(false));
        let (release, wait) = futures_channel::oneshot::channel();
        self.hold_delivery = Some(HeldDeliveryWait {
            produced: produced.clone(),
            release: wait,
        });
        HeldDelivery { produced, release }
    }

    pub fn request_frame(
        &mut self,
        demand: PreviewDemand,
        kernels: Option<Arc<ViewKernels>>,
        queue: &crate::gpu::submission::Queue,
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
            let task = Self::start(
                &demand,
                kernels,
                queue,
                cx,
                #[cfg(test)]
                self.hold_delivery.take(),
            );
            self.current = Some((demand, task));
        }
        self.rendered().cloned()
    }

    fn start(
        demand: &PreviewDemand,
        kernels: Arc<ViewKernels>,
        queue: &crate::gpu::submission::Queue,
        cx: &UiContext<'_, Editor>,
        #[cfg(test)] hold_delivery: Option<HeldDeliveryWait>,
    ) -> Task<FrameOutcome> {
        let demand = demand.clone();
        let queue = queue.clone();
        let prepare = async move {
            let request = demand
                .proxy
                .request_frame(kernels, demand.frame, demand.capture, demand.target)
                .await?;
            let produced = request.produce(&queue).await;
            #[cfg(test)]
            if let Some(hold) = hold_delivery {
                hold.produced.set(true);
                if matches!(hold.release.await, Ok(Delivery::Panic)) {
                    panic!("injected proxy preparation panic");
                }
            }
            produced.and_then(|raster| raster.map(PreparedProxyFrame::display).transpose())
        };
        let mut prepare = AssertUnwindSafe(prepare)
            .catch_unwind()
            .map(|result| {
                result.unwrap_or_else(|_| {
                    Err(Error::Gpu("Proxy preview preparation panicked".into()))
                })
            })
            .boxed_local();
        // Keep resident images drawable in this paint. The task resumes the very same
        // request if either graph construction or image production needs to wait.
        if let Some(result) = prepare.as_mut().now_or_never() {
            if result.is_err() {
                report_failure(&result);
                cx.request_repaint();
            }
            return Task::completed(result);
        }
        let task = cx.spawn(move |cx| async move {
            let result = prepare.await;
            report_failure(&result);
            // The host paints on a later turn, after the task has stored its result.
            cx.request_repaint();
            result
        });
        task.unwrap_or_else(|| Task::completed(Ok(None)))
    }
}

fn report_failure(outcome: &FrameOutcome) {
    if let Err(error) = outcome {
        log::warn!(error = error.to_string(); "proxy_preview_failed");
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
    pub ready: Option<NativePhoto>,
    pub developed_proxy: Option<GpuProxy>,
    pub proxy_task: Option<Task<()>>,
    pub proxy_error: Option<Error>,
    #[cfg(test)]
    pub proxy_gate: Option<futures_channel::oneshot::Receiver<Result<(), Error>>>,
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
