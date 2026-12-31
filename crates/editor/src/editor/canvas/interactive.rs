//! Selected image demand, latest-request coalescing, and coherent presentation.
use crate::{
    Error,
    application::{Executor, Task},
    frame_raster::FrameRaster,
    rendering::{
        OutputTarget,
        preview::{DisplayFrame, PhotographRequest, PreviewRenderer, ViewCompositor, ViewImages},
    },
    scan::CapturedSource,
};
use futures_util::FutureExt;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

mod navigation;
use navigation::Navigation;

#[cfg(test)]
use crate::editor::*;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

#[cfg(test)]
type GraphGate =
    futures_util::future::Shared<futures_util::future::BoxFuture<'static, Result<(), Error>>>;

/// One captured view request and the immutable pixels needed to produce it.
#[derive(Clone)]
pub(in crate::editor) struct Demand {
    pub frame: FrameRaster,
    pub fit_output: [u32; 2],
    pub pixels: Arc<CapturedSource>,
    pub capture: PhotographRequest,
    pub target: OutputTarget,
    #[cfg(test)]
    graph_gate: Option<GraphGate>,
}

impl Demand {
    pub(in crate::editor) fn new(
        pixels: Arc<CapturedSource>,
        frame: FrameRaster,
        fit_output: [u32; 2],
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Self {
        Self {
            frame,
            fit_output,
            pixels,
            capture,
            target,
            #[cfg(test)]
            graph_gate: None,
        }
    }

    pub(in crate::editor) fn same_calculation(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || self.same_source(other)
                && self.same_layout(other)
                && self.capture == other.capture
                && self.target == other.target
    }

    fn same_layout(&self, other: &Self) -> bool {
        self.frame == other.frame && self.fit_output == other.fit_output
    }

    pub(in crate::editor) fn same_source(&self, other: &Self) -> bool {
        self.capture.is_inspection() == other.capture.is_inspection()
            && (Arc::ptr_eq(&self.pixels, &other.pixels)
                || self.pixels.identity() == other.pixels.identity())
    }
}

/// Submitted detail and Fit are always replaced as one pair.
pub(in crate::editor) struct Frame {
    sequence: u64,
    request: Arc<Demand>,
    images: ViewImages,
}

impl Frame {
    fn satisfies(&self, wanted: &Demand) -> bool {
        self.request.same_calculation(wanted) && self.images.detail.frame() == wanted.frame
    }

    fn images(&self) -> impl Iterator<Item = &Arc<DisplayFrame>> {
        std::iter::once(&self.images.detail).chain(self.images.underlay.iter())
    }

    fn in_flight(&self) -> bool {
        self.images().any(|image| image.in_flight())
    }

    async fn completed(&self) {
        for image in self.images() {
            image.completion().wait().await;
        }
    }
}

#[derive(Default)]
struct MailboxState {
    sequence: u64,
    demand: Option<Arc<Demand>>,
    // At most one superseded, coherent pair while the task follows newer demand.
    progress: Option<Arc<Frame>>,
    #[cfg(test)]
    production_gate: Option<(
        futures_channel::oneshot::Sender<()>,
        futures_channel::oneshot::Receiver<()>,
    )>,
}
#[derive(Default)]
pub(in crate::editor) struct Mailbox(Mutex<MailboxState>, pub event_listener::Event);

type Prepared = Result<Option<Arc<Frame>>, Error>;

#[derive(Default)]
pub(in crate::editor) struct WorkingView {
    pub(in crate::editor) task: Option<Task<Prepared>>,
    pub(in crate::editor) renderer: Option<Arc<PreviewRenderer>>,
    intent: Option<(FrameRaster, PhotographRequest, OutputTarget)>,
    revision: u64,
    #[cfg(test)]
    changed_at: Option<std::time::Instant>,
    mailbox: Arc<Mailbox>,
    pub(in crate::editor) compositor: Option<Arc<ViewCompositor>>,
    frame: Option<Arc<Frame>>,
    regrade: Option<Task<Option<Arc<Frame>>>>,
    wanted: Option<Arc<Demand>>,
    navigation: Navigation,
    pub displayed: Option<Arc<DisplayFrame>>,
    pub updating: bool,
    error: Option<Error>,
    #[cfg(test)]
    pub(in crate::editor) proxy_only: bool,
    #[cfg(test)]
    pub(in crate::editor) fail_next: Option<Error>,
}

impl WorkingView {
    #[cfg(test)]
    pub(in crate::editor) fn new(renderer: Arc<PreviewRenderer>) -> Self {
        let compositor = super::preview::compositor(&renderer);
        Self::with_resources(Some(renderer), compositor)
    }

    pub(super) fn with_resources(
        renderer: Option<Arc<PreviewRenderer>>,
        compositor: Option<Arc<ViewCompositor>>,
    ) -> Self {
        let mut state = Self::default();
        state.renderer = renderer;
        state.compositor = compositor;
        state
    }

    pub(in crate::editor) fn for_visit(&self) -> Self {
        let mut next = Self::with_resources(self.renderer.clone(), self.compositor.clone());
        next.revision = self.revision;
        #[cfg(test)]
        {
            next.proxy_only = self.proxy_only;
        }
        next
    }

    pub(in crate::editor) fn observe(
        &mut self,
        frame: FrameRaster,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> bool {
        let intent = (frame, capture, target);
        if self.intent.as_ref() == Some(&intent) {
            return false;
        }

        self.intent = Some(intent);
        self.revision += 1;
        #[cfg(test)]
        {
            self.changed_at = Some(std::time::Instant::now());
        }
        true
    }

    pub(in crate::editor) fn revision(&self) -> Option<u64> {
        self.intent.as_ref().map(|_| self.revision)
    }

    #[cfg(test)]
    pub(in crate::editor) fn capture(&self) -> Option<&PhotographRequest> {
        self.intent.as_ref().map(|(_, capture, _)| capture)
    }

    #[cfg(test)]
    pub(in crate::editor) fn idle(&self) -> bool {
        !self.updating
            && !self.prepared().is_some_and(|pair| pair.in_flight())
            && self
                .changed_at
                .is_some_and(|changed_at| changed_at.elapsed() >= Duration::from_millis(250))
            && self
                .intent
                .as_ref()
                .is_some_and(|(frame, capture, target)| {
                    self.displayed.as_ref().is_some_and(|rendered| {
                        rendered.frame() == *frame
                            && rendered.matches_photograph(capture)
                            && rendered.target() == *target
                            && !rendered.in_flight()
                    })
                })
    }

    pub(in crate::editor) fn enabled(&self) -> bool {
        self.renderer.is_some()
    }

    pub(in crate::editor) fn device(&self) -> Option<&wgpu::Device> {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.evaluation().device())
    }

    pub(in crate::editor) fn queue(&self) -> Option<&crate::gpu::submission::Queue> {
        self.renderer.as_ref().map(|renderer| renderer.queue())
    }

    // A regraded grid can hide a superseded submission that the acquisition
    // task still awaits. Its completion matters even if the visible pair is idle.
    fn awaiting_gpu(&self) -> bool {
        self.prepared().is_some_and(|pair| pair.in_flight())
            || self.preparing() && self.queue().is_some_and(|queue| queue.pending())
    }

    pub(super) fn hold(&mut self, target: OutputTarget) -> Option<Arc<DisplayFrame>> {
        self.displayed = self.wanted.clone().and_then(|wanted| {
            self.present(wanted.frame)
                // Only a compositor error admits a direct fallback to its parents.
                // No compatible input means there is nothing to hold.
                .unwrap_or_else(|_| {
                    let images = &self.prepared()?.images;
                    Some(images.underlay.as_ref().unwrap_or(&images.detail).clone())
                })
                .filter(|rendered| rendered.target() == target)
        });
        self.updating = true;
        self.displayed.clone()
    }

    pub(in crate::editor) fn clear(&mut self) {
        self.intent = None;
        #[cfg(test)]
        {
            self.changed_at = None;
        }
        self.retire_support();
    }

    fn retire_support(&mut self) {
        self.task = None;
        let mut mailbox = self.mailbox.0.lock().unwrap();
        let retired = mailbox.demand.take();
        mailbox.progress = None;

        self.frame = None;
        self.regrade = None;
        self.wanted = None;
        self.navigation = Navigation::default();
        self.displayed = None;
        self.updating = false;
        self.error = None;
        drop(mailbox);
        drop(retired);
        self.mailbox.1.notify(usize::MAX);
    }

    #[cfg(test)]
    pub(in crate::editor) fn hold_navigation_candidate(&mut self, held: bool) {
        self.navigation.hold_candidate(held);
    }

    #[cfg(test)]
    pub(in crate::editor) fn regional(&self) -> Option<&Arc<DisplayFrame>> {
        self.prepared().map(|frame| &frame.images.detail)
    }

    #[cfg(test)]
    fn underlay(&self) -> Option<&Arc<DisplayFrame>> {
        self.prepared()?.images.underlay.as_ref()
    }

    pub(in crate::editor) fn preparing(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.get().is_none())
    }

    fn result(&self) -> Option<&Prepared> {
        self.task.as_ref()?.get()
    }

    fn prepared(&self) -> Option<&Arc<Frame>> {
        self.result()
            .and_then(|result| result.as_ref().ok()?.as_ref())
            .or(self.frame.as_ref())
    }

    pub(in crate::editor) fn error(&self) -> Option<&Error> {
        self.error
            .as_ref()
            .or_else(|| self.result()?.as_ref().err())
    }

    #[cfg(test)]
    pub(in crate::editor) fn completed_capture(&self) -> Option<&PhotographRequest> {
        self.prepared()
            .filter(|_| self.support_ready())
            .map(|frame| &frame.request.capture)
    }

    pub(in crate::editor) fn support_ready(&self) -> bool {
        self.prepared()
            .zip(self.wanted.as_ref())
            .is_some_and(|(frame, wanted)| frame.satisfies(wanted))
    }

    #[cfg(test)]
    pub(in crate::editor) fn requested_source(&self) -> Option<&Arc<CapturedSource>> {
        self.wanted.as_ref().map(|wanted| &wanted.pixels)
    }

    #[cfg(test)]
    pub(in crate::editor) fn current_frame(&self) -> Option<FrameRaster> {
        self.wanted.as_ref().map(|wanted| wanted.frame)
    }

    fn request_in(&mut self, demand: Demand, cx: &Executor<'_>) {
        let regrade = self.request(demand);
        self.start(cx);
        if self.preparing()
            && let Some(sequence) = regrade
        {
            self.regrade_previous(sequence, cx);
        }
    }

    // Only a new edit justifies regrading the previous grid. Pans and worker
    // wakes must not repeatedly plan a second batch for the same capture.
    fn request(&mut self, demand: Demand) -> Option<u64> {
        if self
            .wanted
            .as_ref()
            .is_some_and(|wanted| !wanted.same_source(&demand))
        {
            self.retire_support();
        }
        // Once the owner observes completion, keep just the latest pair. While
        // preparing, the previous pair remains available for immediate navigation.
        if let Some(result) = self.result() {
            match result {
                Ok(Some(frame)) => self.frame = Some(frame.clone()),
                Ok(None) => {}
                Err(error) => self.error = Some(error.clone()),
            }
            self.task = None;
            self.regrade = None;
        }
        if let Some(result) = self.regrade.as_ref().and_then(|task| task.get()) {
            if let Some(frame) = result
                && self
                    .frame
                    .as_ref()
                    .is_none_or(|current| current.sequence < frame.sequence)
            {
                self.frame = Some(frame.clone());
            }
            self.regrade = None;
        }
        let mut state = self.mailbox.0.lock().unwrap();
        if let Some(frame) = state.progress.take()
            && self
                .frame
                .as_ref()
                .is_none_or(|current| current.sequence < frame.sequence)
        {
            self.frame = Some(frame);
        }
        if state
            .demand
            .as_ref()
            .is_some_and(|current| current.same_calculation(&demand))
        {
            return None;
        }
        self.error = None;
        let demand = Arc::new(demand);
        log::debug!(
            width = demand.frame.output[0],
            height = demand.frame.output[1];
            "working_view_requested"
        );
        self.wanted = Some(demand.clone());
        state.sequence += 1;
        let regrade = state
            .demand
            .as_ref()
            .is_some_and(|old| old.capture != demand.capture || old.target != demand.target);
        if regrade
            || state.demand.as_ref().is_none_or(|old| {
                old.frame.composition != demand.frame.composition
                    || old.fit_output != demand.fit_output
            })
        {
            self.regrade = None;
        }
        state.demand = Some(demand);
        let sequence = state.sequence;
        drop(state);
        self.mailbox.1.notify(usize::MAX);
        #[cfg(test)]
        if let Some(error) = self.fail_next.take() {
            self.preparation_failed(error);
        }
        regrade.then_some(sequence)
    }

    pub(super) fn presentation_failed(&mut self, error: Error) {
        if self.error() != Some(&error) {
            self.log_failure("presentation", "current", None, &error);
            if matches!(error, Error::GpuOutOfMemory(_))
                && let Some(renderer) = &self.renderer
            {
                renderer.evaluation().evict_optional();
            }
        }
        self.error = Some(error);
    }

    fn needs_preparation(&self) -> bool {
        self.wanted.is_some() && self.error().is_none() && !self.support_ready()
    }

    fn log_failure(
        &self,
        phase: &str,
        disposition: &str,
        request: Option<&Demand>,
        error: impl std::fmt::Display,
    ) {
        log::warn!(
            phase = phase,
            disposition = disposition,
            error = error.to_string(),
            request_frame:? = request.map(|demand| demand.frame),
            wanted_frame:? = self.wanted.as_ref().map(|demand| demand.frame),
            inspection:? = request.map(|demand| demand.capture.is_inspection()),
            pressure:? = crate::sys::memory_pressure();
            "working_view_failed"
        );
    }

    pub(in crate::editor) fn preparation_failed(&mut self, error: Error) {
        self.log_failure("preparation", "current", self.wanted.as_deref(), &error);
        self.error = Some(error);
    }

    // The new viewport may be waiting for source pixels while an edit on the
    // previous grid only needs a shader. A miss here is not a viewport error.
    fn regrade_previous(&mut self, sequence: u64, cx: &Executor<'_>) {
        let Some(previous) = self.frame.clone() else {
            return;
        };
        let wanted = self.wanted.as_ref().unwrap();
        let frame = previous.images.detail.frame();
        if frame == wanted.frame || frame.composition != wanted.frame.composition {
            return;
        }
        let renderer = self.renderer.clone().unwrap();
        let request = Arc::new(Demand {
            frame,
            ..(**wanted).clone()
        });
        let mut work = Box::pin(async move {
            previous.completed().await;
            let images = renderer
                .regrade_view(
                    &request.pixels,
                    &request.capture,
                    frame,
                    request.target,
                    request.fit_output,
                )
                .await
                .ok()??;
            Some(Arc::new(Frame {
                request,
                sequence,
                images,
            }))
        });
        if let Some(result) = work.as_mut().now_or_never() {
            if let Some(frame) = result {
                self.frame = Some(frame);
            }
        } else {
            let repaint = cx.clone();
            self.regrade = cx.spawn(async move {
                let frame = work.await;
                if frame.is_some() {
                    repaint.request_repaint();
                }
                frame
            });
        }
    }

    fn present(&mut self, frame: FrameRaster) -> Result<Option<Arc<DisplayFrame>>, Error> {
        let Some(pair) = self.prepared().cloned() else {
            return Ok(None);
        };
        // Fit covers its own composition only. Reprojecting a cropped pair into
        // an uncropped viewport would label the missing margins as covered.
        if pair.images.detail.frame().composition != frame.composition {
            return Ok(None);
        }

        self.navigation
            .present(self.compositor.as_deref(), &pair.images, frame)
            .map(Some)
    }
}

impl Drop for WorkingView {
    fn drop(&mut self) {
        self.retire_support();
    }
}

// Physical acquisition follows the latest captured demand while retaining one admission.
async fn prepare_images(
    mailbox: &Arc<Mailbox>,
    renderer: &Arc<PreviewRenderer>,
    repaint: impl Fn(),
) -> Prepared {
    let context = renderer.evaluation();
    loop {
        let (demand, sequence) = {
            let state = mailbox.0.lock().unwrap();
            let Some(demand) = &state.demand else {
                return Ok(None);
            };
            (demand.clone(), state.sequence)
        };
        let frame = demand.frame;
        let started = std::time::Instant::now();
        let trace = |phase: &str| {
            log::debug!(
                phase = phase,
                seconds = started.elapsed().as_secs_f64(),
                width = frame.output[0],
                height = frame.output[1],
                retained_bytes = context.retained_bytes(),
                cache_limit = context.cache_policy().generated_bytes;
                "working_view_phase"
            );
        };
        trace("acquisition_started");
        let cancelled = || {
            mailbox
                .0
                .lock()
                .unwrap()
                .demand
                .as_ref()
                .is_none_or(|latest| !demand.same_source(latest) || !demand.same_layout(latest))
        };
        let changed = mailbox.1.listen();
        if cancelled() {
            continue;
        }
        // A superseded graph need not finish acquiring inputs. Once production starts,
        // same-layout captures can still complete while newer controls coalesce.
        let describe = async {
            #[cfg(test)]
            if let Some(gate) = &demand.graph_gate {
                gate.clone().await?;
            }
            renderer
                .working_view(
                    &demand.pixels,
                    &demand.capture,
                    demand.frame,
                    demand.target,
                    demand.fit_output,
                )
                .await
        };
        let Some(rendering) = futures_lite::future::or(
            async {
                changed.await;
                None
            },
            async { Some(describe.await) },
        )
        .await
        else {
            continue;
        };
        let result = async {
            let rendering = rendering?;
            trace("graph_described");
            #[cfg(test)]
            {
                let gate = mailbox.0.lock().unwrap().production_gate.take();
                if let Some((entered, release)) = gate {
                    let _ = entered.send(());
                    let _ = release.await;
                }
            }
            let retired = async {
                loop {
                    let changed = mailbox.1.listen();
                    if cancelled() {
                        return Err(Error::Cancelled);
                    }
                    changed.await;
                }
            };
            let images = futures_lite::future::or(retired, rendering).await?;
            trace("processed_ready");
            Ok(Some(Arc::new(Frame {
                request: demand.clone(),
                sequence,
                images,
            })))
        }
        .await;
        trace("acquisition_finished");
        if cancelled() {
            continue;
        }
        if matches!(&result, Err(Error::GpuOutOfMemory(_))) {
            context.evict_optional();
        }
        let progress = {
            let mut state = mailbox.0.lock().unwrap();
            let Some(latest) = state.demand.as_ref() else {
                return Ok(None);
            };
            if demand.same_calculation(latest) {
                log::debug!(succeeded = result.is_ok(); "working_view_acquired");
                if let Err(error) = &result {
                    log::warn!(error = error.to_string(), request_frame:? = frame; "working_view_failed");
                }
                return result;
            }
            let Ok(Some(frame)) = result else {
                continue;
            };
            state.progress = Some(frame.clone());
            frame
        };
        repaint();
        // The pair is drawable immediately, but another submission waits
        // for both images. Only then read the latest coalesced controls.
        progress.completed().await;
    }
}

#[cfg(test)]
impl Editor {
    fn request_working(&mut self, demand: Demand, cx: &UiContext<'_, Self>) {
        let working = &mut self.document.view().preview_mut().working;
        working.request_in(demand, &cx.executor());
    }
}

impl WorkingView {
    pub(super) fn show(
        &mut self,
        demand: Option<Demand>,
        context: &egui::Context,
        executor: &Executor<'_>,
    ) -> Result<Option<Arc<DisplayFrame>>, Error> {
        if !self.enabled() {
            return Ok(None);
        }
        let Some(demand) = demand else {
            self.clear();
            return Ok(None);
        };

        let frame = demand.frame;
        let target = demand.target;
        self.observe(frame, demand.capture.clone(), target);
        if self.awaiting_gpu() {
            self.device()
                .unwrap()
                .poll(wgpu::PollType::Poll)
                .map_err(|error| Error::Gpu(error.to_string()))?;
        }
        self.request_in(demand, executor);
        if let Some(error) = self.error() {
            return Err(error.clone());
        }
        if self.awaiting_gpu() {
            context.request_repaint_after(Duration::from_millis(8));
        }
        self.displayed = self
            .present(frame)?
            .filter(|rendered| rendered.target() == target);
        self.updating = !self.support_ready()
            || self
                .displayed
                .as_ref()
                .is_none_or(|rendered| rendered.frame() != frame);
        if self.displayed.is_none() {
            context.request_repaint_after(Duration::from_millis(16));
        }

        Ok(self.displayed.clone())
    }

    fn start(&mut self, cx: &Executor<'_>) {
        if self.preparing() {
            // Moving a slider back to the held image withdraws the queued edit.
            if self.support_ready() {
                self.task = None;
                self.regrade = None;
            }
            return;
        }
        if !self.needs_preparation() {
            return;
        }
        #[cfg(test)]
        if self.proxy_only {
            return;
        }
        let Some(renderer) = self.renderer.clone() else {
            self.preparation_failed(Error::Gpu("Working-source services unavailable".into()));
            return;
        };

        let mailbox = self.mailbox.clone();
        let previous = self.frame.clone();
        let repaint = cx.clone();
        let mut work = Box::pin(async move {
            if let Some(previous) = previous {
                previous.completed().await;
            }
            prepare_images(&mailbox, &renderer, || repaint.request_repaint()).await
        });

        // Keep resident edits in this paint. If the previous submission, graph
        // inputs or evaluation suspend, the one admitted task resumes this future.
        if self.frame.is_some()
            && let Some(result) = work.as_mut().now_or_never()
        {
            match result {
                Ok(pair) => self.frame = pair,
                Err(error) => self.error = Some(error),
            }
            self.regrade = None;
            return;
        }
        let repaint = cx.clone();
        let Some(task) = cx.spawn(async move {
            #[cfg(test)]
            crate::background::await_dispatch().await;
            let result = work.await;
            repaint.request_repaint();
            result
        }) else {
            self.preparation_failed(Error::Gpu("Application stopped".into()));
            return;
        };
        self.task = Some(task);
    }
}
