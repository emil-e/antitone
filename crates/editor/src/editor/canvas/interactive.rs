//! Selected image demand, latest-request coalescing, and coherent presentation.
use crate::editor::*;
use crate::frame_raster::FrameRaster;
use crate::rendering::preview::{
    DisplayFrame, PhotographRequest, PreparedView, PreviewRenderer, ViewCompositor, ViewImages,
    ViewWork,
};

mod navigation;
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use navigation::Navigation;
use std::sync::{Mutex, OnceLock};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

type Rendering = Shared<BoxFuture<'static, Result<Arc<ViewWork>, Error>>>;

/// One captured view request and the immutable pixels needed to produce it.
pub(in crate::editor) struct Demand {
    pub frame: FrameRaster,
    pub fit_output: [u32; 2],
    pub pixels: Arc<DevelopedSource>,
    pub capture: PhotographRequest,
    pub target: OutputTarget,
    rendering: OnceLock<Rendering>,
}
impl Clone for Demand {
    fn clone(&self) -> Self {
        Self {
            frame: self.frame,
            fit_output: self.fit_output,
            pixels: self.pixels.clone(),
            capture: self.capture.clone(),
            target: self.target,
            rendering: OnceLock::new(),
        }
    }
}

impl Demand {
    // Support refresh and acquisition drive the same graph, even if its first poll suspended.
    fn rendering<F>(&self, start: impl FnOnce() -> F) -> Rendering
    where
        F: Future<Output = Result<ViewWork, Error>> + Send + 'static,
    {
        self.rendering
            .get_or_init(|| start().map(|work| work.map(Arc::new)).boxed().shared())
            .clone()
    }

    pub(in crate::editor) fn same_calculation(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || self.pixels.identity() == other.pixels.identity()
                && self.same_layout(other)
                && self.capture == other.capture
                && self.target == other.target
    }

    fn same_layout(&self, other: &Self) -> bool {
        self.frame == other.frame && self.fit_output == other.fit_output
    }

    pub(in crate::editor) fn same_source(&self, other: &Self) -> bool {
        self.pixels.identity() == other.pixels.identity()
            && self.capture.is_inspection() == other.capture.is_inspection()
    }
}

/// A captured request's detail and navigation image products.
pub(in crate::editor) struct Frame {
    sequence: u64,
    pub source: PreparedView,
    pub underlay: Option<PreparedView>,
    pub request: Arc<Demand>,
}
impl Frame {
    #[cfg(test)]
    pub(in crate::editor) fn images(&self) -> impl Iterator<Item = &PreparedView> {
        std::iter::once(&self.source).chain(self.underlay.iter())
    }

    fn from_images(request: Arc<Demand>, sequence: u64, images: ViewImages) -> Self {
        Self {
            sequence,
            request,
            source: images.detail,
            underlay: images.underlay,
        }
    }

    fn validate(&self, wanted: &Demand) -> Result<(), Error> {
        if self.satisfies(wanted) {
            Ok(())
        } else {
            Err(Error::InvalidParameter(
                "acquired view does not satisfy requested source/layout",
            ))
        }
    }

    pub(in crate::editor) fn satisfies(&self, wanted: &Demand) -> bool {
        self.request.same_calculation(wanted) && self.source.frame() == wanted.frame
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
    pub(in crate::editor) task: Option<crate::application::Task<Prepared>>,
    pub(in crate::editor) renderer: Option<Arc<PreviewRenderer>>,
    intent: Option<(FrameRaster, PhotographRequest, OutputTarget)>,
    revision: u64,
    #[cfg(test)]
    changed_at: Option<std::time::Instant>,
    mailbox: Arc<Mailbox>,
    pub(in crate::editor) compositor: Option<Arc<ViewCompositor>>,
    frame: Option<Arc<Frame>>,
    underlay_rendered: Option<Arc<DisplayFrame>>,
    wanted: Option<Arc<Demand>>,
    rendered: Option<Arc<DisplayFrame>>,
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
            && !self.colour_in_flight()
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

    pub(in crate::editor) fn hold(&mut self, target: OutputTarget) -> Option<Arc<DisplayFrame>> {
        self.displayed = self.wanted.clone().and_then(|wanted| {
            self.present(wanted.frame)
                // Only a compositor error admits a direct fallback to its parents.
                // No compatible input means there is nothing to hold.
                .unwrap_or_else(|_| {
                    self.underlay_rendered
                        .clone()
                        .or_else(|| self.rendered.clone())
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
        self.underlay_rendered = None;
        self.wanted = None;
        self.rendered = None;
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
        self.rendered.as_ref()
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
    pub(in crate::editor) fn requested_source(&self) -> Option<&Arc<DevelopedSource>> {
        self.wanted.as_ref().map(|wanted| &wanted.pixels)
    }

    #[cfg(test)]
    pub(in crate::editor) fn current_frame(&self) -> Option<FrameRaster> {
        self.wanted.as_ref().map(|wanted| wanted.frame)
    }

    pub(in crate::editor) fn request(&mut self, demand: Demand) {
        if self
            .wanted
            .as_ref()
            .is_some_and(|wanted| wanted.capture.is_inspection() != demand.capture.is_inspection())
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
        if let Some(current) = &state.demand {
            if current.same_calculation(&demand) {
                return;
            }
            if !current.same_source(&demand) {
                self.frame = None;
            }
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
        // Only a new edit justifies trying the previous grid. Pans and worker
        // wakes must not repeatedly plan a second batch for the same capture.
        let regrade = state
            .demand
            .as_ref()
            .is_some_and(|old| old.capture != demand.capture || old.target != demand.target);
        state.demand = Some(demand.clone());
        let sequence = state.sequence;
        drop(state);
        self.refresh_support(demand, sequence, regrade);
        self.mailbox.1.notify(usize::MAX);
        #[cfg(test)]
        if let Some(error) = self.fail_next.take() {
            self.preparation_failed(error);
        }
    }

    pub(in crate::editor) fn presentation_failed(&mut self, error: Error) {
        if self.error() != Some(&error) {
            self.log_failure("presentation", "current", None, &error);
            if matches!(error, Error::GpuOutOfMemory(_))
                && let Some(frame) = self.prepared()
            {
                frame.source.evict_optional();
            }
        }
        self.error = Some(error);
    }

    fn needs_preparation(&self) -> bool {
        self.wanted.is_some() && self.error().is_none() && !self.support_ready()
    }

    pub(in crate::editor) fn log_failure(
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

    fn refresh_support(&mut self, wanted: Arc<Demand>, sequence: u64, regrade: bool) {
        let Some(frame) = &self.frame else {
            return;
        };
        let renderer = self
            .renderer
            .as_ref()
            .expect("a completed view has a renderer");
        let describe = |grid| {
            renderer.working_view(
                &wanted.pixels,
                &wanted.capture,
                grid,
                wanted.target,
                wanted.fit_output,
            )
        };
        let rendering = wanted.rendering(|| describe(wanted.frame));
        let Some(rendering) = rendering.now_or_never() else {
            return;
        };
        match rendering {
            Ok(rendering) => {
                // A pan can need new source work while an exposure edit is drawable
                // on the previous grid. Only use a complete, immediately ready batch.
                let images = rendering.ready().or_else(|| {
                    let previous = frame.source.frame();
                    if !regrade
                        || previous == wanted.frame
                        || previous.composition != wanted.frame.composition
                    {
                        return None;
                    }
                    describe(previous).now_or_never()?.ok()?.ready()
                });
                if let Some(images) = images {
                    self.frame = Some(Arc::new(Frame::from_images(wanted, sequence, images)));
                }
            }
            Err(error) => {
                self.log_failure("rendering", "current", Some(&wanted), &error);
                self.error = Some(error);
            }
        }
    }

    #[cfg(test)]
    fn source(&self) -> Option<&PreparedView> {
        self.prepared().map(|frame| &frame.source)
    }
    #[cfg(test)]
    fn underlay(&self) -> Option<&PreparedView> {
        self.prepared().and_then(|frame| frame.underlay.as_ref())
    }

    fn render(&mut self, context: &egui::Context) -> Result<(), Error> {
        if self.colour_in_flight() {
            self.device()
                .unwrap()
                .poll(wgpu::PollType::Poll)
                .map_err(|error| Error::Gpu(error.to_string()))?;
            if self.colour_in_flight() {
                context.request_repaint_after(Duration::from_millis(8));
            }
        }
        let wanted = self
            .wanted
            .as_ref()
            .expect("requested physical view")
            .clone();
        if let Some(error) = self.error() {
            return Err(error.clone());
        }
        let Some(frame) = self.prepared().cloned() else {
            self.updating = true;
            return Ok(());
        };
        let matches = |rendered: &DisplayFrame, index: usize| {
            let source = if index == 0 {
                &frame.source
            } else {
                frame.underlay.as_ref().unwrap()
            };
            source.matches_display(rendered)
        };
        let changed = self
            .rendered
            .as_ref()
            .is_none_or(|rendered| !matches(rendered, 0))
            || frame.underlay.is_some()
                && self
                    .underlay_rendered
                    .as_ref()
                    .is_none_or(|rendered| !matches(rendered, 1));
        if changed {
            if self.colour_in_flight() {
                context.request_repaint_after(Duration::from_millis(8));
                self.updating = true;
                return Ok(());
            }
            let render_source = |source: &PreparedView, previous: Option<&Arc<DisplayFrame>>| {
                if let Some(rendered) = previous.filter(|rendered| source.matches_display(rendered))
                {
                    Ok(rendered.clone())
                } else {
                    source.display()
                }
            };
            let detail = render_source(&frame.source, self.rendered.as_ref())?;
            let underlay = frame
                .underlay
                .as_ref()
                .map(|underlay| {
                    if underlay.same_product(&frame.source) {
                        Ok(detail.clone())
                    } else {
                        render_source(underlay, self.underlay_rendered.as_ref())
                    }
                })
                .transpose()?;
            self.rendered = Some(detail);
            self.underlay_rendered = underlay;
        }
        self.updating = !frame.satisfies(&wanted);
        Ok(())
    }

    fn colour_in_flight(&self) -> bool {
        [&self.rendered, &self.underlay_rendered]
            .into_iter()
            .flatten()
            .any(|rendered| rendered.in_flight())
    }

    fn present(&mut self, frame: FrameRaster) -> Result<Option<Arc<DisplayFrame>>, Error> {
        // Fit covers its own composition only. Reprojecting a cropped pair into
        // an uncropped viewport would label the missing margins as covered.
        let is_current_source = |rendered: &DisplayFrame| {
            self.wanted.as_ref().is_some_and(|wanted| {
                rendered.matches_camera(&wanted.pixels)
                    && rendered.is_inspection() == wanted.capture.is_inspection()
                    && rendered.frame().composition == frame.composition
            })
        };
        let Some(detail) = self
            .rendered
            .as_ref()
            .filter(|rendered| is_current_source(rendered))
        else {
            return Ok(None);
        };

        self.navigation
            .present(
                self.compositor.as_deref(),
                detail,
                self.underlay_rendered.as_ref(),
                frame,
            )
            .map(Some)
    }
}

impl Drop for WorkingView {
    fn drop(&mut self) {
        let mut mailbox = self.mailbox.0.lock().unwrap();
        let retired = mailbox.demand.take();
        mailbox.progress = None;

        drop(mailbox);
        drop(retired);
        self.mailbox.1.notify(usize::MAX);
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
        let describe = demand.rendering(|| {
            renderer.working_view(
                &demand.pixels,
                &demand.capture,
                demand.frame,
                demand.target,
                demand.fit_output,
            )
        });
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
            let Some(images) = rendering.produce(&cancelled).await? else {
                return Ok(None);
            };
            trace("processed_ready");
            let frame = Frame::from_images(demand.clone(), sequence, images);
            frame.validate(&demand)?;
            Ok(Some(Arc::new(frame)))
        }
        .await;
        trace("acquisition_finished");
        if cancelled() {
            continue;
        }
        if matches!(&result, Err(Error::GpuOutOfMemory(_))) {
            context.evict_optional();
        }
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
        if let Ok(Some(frame)) = result {
            state.progress = Some(frame);
            drop(state);
            repaint();
        }
    }
}

impl Editor {
    pub(in crate::editor) fn preview_status(&self) -> Option<(ui::ContextualStatus, Error)> {
        if let Some((status, error)) = self.preview_failure_status() {
            return Some((status, error.clone()));
        }
        let issue = match &self.canvas_frame.displayed {
            Some(frame) => self.display.renderer.as_ref()?.preview_issue(frame.view()),
            None => self.project_display_issue(),
        }?;
        let message = format!("{} — preview omits it", issue.summary());
        Some((
            ui::ContextualStatus::new(ui::StatusLevel::Warning, message),
            issue.cause().clone(),
        ))
    }

    pub(in crate::editor) fn preview_failure_status(
        &self,
    ) -> Option<(ui::ContextualStatus, &Error)> {
        let displayed = self.canvas_frame.displayed.is_some();
        let error = self.document.visit.preview.failure(displayed)?;
        let preview = if displayed {
            "Preview not updated — showing previous image"
        } else {
            "Preview unavailable"
        };
        let reason = match error {
            Error::GpuOutOfMemory(_) => "not enough graphics memory",
            _ => "calculation failed",
        };
        Some((
            ui::ContextualStatus::new(ui::StatusLevel::Error, format!("{preview}: {reason}")),
            error,
        ))
    }

    #[cfg(test)]
    fn request_working(&mut self, demand: Demand, cx: &UiContext<'_, Self>) {
        self.document.visit.preview.working.request(demand);
        self.start_working_preview(cx);
    }

    pub(in crate::editor) fn start_working_preview(&mut self, cx: &UiContext<'_, Self>) {
        if !self.allow_close {
            self.document.visit.preview.working.start(&cx.executor());
        }
    }
}

impl WorkingView {
    pub(in crate::editor) fn show(
        &mut self,
        pixels: Option<&Arc<DevelopedSource>>,
        frame: FrameRaster,
        fit_output: [u32; 2],
        capture: &PhotographRequest,
        context: &egui::Context,
        output: &super::preview::Output<'_, '_>,
    ) -> Result<Option<Arc<DisplayFrame>>, Error> {
        if !self.enabled() {
            return Ok(None);
        }
        let Some(pixels) = pixels else {
            self.clear();
            return Ok(None);
        };
        let target = output.target;
        self.observe(frame, capture.clone(), target);
        self.request(Demand {
            frame,
            fit_output,
            pixels: pixels.clone(),
            capture: capture.clone(),
            target,
            rendering: OnceLock::new(),
        });
        if !output.closing {
            self.start(&output.executor);
        }
        self.render(context)?;
        self.displayed = self
            .present(frame)?
            .filter(|rendered| rendered.target() == target);
        self.updating |= self.displayed.as_ref().is_none_or(|rendered| {
            self.wanted.as_ref().is_none_or(|wanted| {
                !(rendered.frame() == wanted.frame
                    && rendered.matches_photograph(capture)
                    && rendered.target() == target)
            })
        });
        if self.displayed.is_none() && self.error().is_none() {
            context.request_repaint_after(Duration::from_millis(16));
        }

        Ok(self.displayed.clone())
    }

    fn start(&mut self, cx: &crate::application::Executor<'_>) {
        if self.preparing() || !self.needs_preparation() {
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
        let repaint = cx.clone();
        let Some(task) = cx.spawn(async move {
            #[cfg(test)]
            crate::background::await_dispatch().await;
            let result = prepare_images(&mailbox, &renderer, || repaint.request_repaint()).await;
            repaint.request_repaint();
            result
        }) else {
            self.preparation_failed(Error::Gpu("Application stopped".into()));
            return;
        };
        self.task = Some(task);
    }
}
