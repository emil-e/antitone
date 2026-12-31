use crate::{
    Error,
    application::{Executor, Task},
    evaluation::Completion,
    frame_raster::FrameRaster,
    rendering::OutputTarget,
    rendering::preview::{DisplayFrame, GpuCaptureProxy, PhotographRequest, PreviewRenderer},
};
use futures_util::FutureExt;
use std::{panic::AssertUnwindSafe, sync::Arc};

#[cfg(test)]
use std::rc::Rc;

#[derive(Clone)]
pub(in crate::editor) struct Demand {
    pub proxy: Arc<GpuCaptureProxy>,
    pub frame: FrameRaster,
    pub capture: PhotographRequest,
    pub target: OutputTarget,
}

impl Demand {
    fn matches(&self, other: &Self) -> bool {
        self.proxy.same_source(&other.proxy)
            && self.frame == other.frame
            && self.capture == other.capture
            && self.target == other.target
    }
}

struct Request {
    demand: Demand,
    task: Task<FrameOutcome>,
    previous: Completion,
}

impl Request {
    // Replacing a waiter withdraws that edit, not the submission it was waiting on.
    fn outstanding(&self) -> Completion {
        match self.task.get() {
            Some(Ok(frame)) => frame.completion(),
            Some(Err(_)) => Completion::default(),
            None => self.previous.clone(),
        }
    }
}

#[derive(Default)]
pub(in crate::editor) struct Preview {
    current: Option<Request>,
    pass: Option<u64>,
    multiple: bool,
    concurrent: Vec<(u64, Request)>,
    #[cfg(test)]
    hold_delivery: Option<HeldDeliveryWait>,
}

type FrameOutcome = Result<Arc<DisplayFrame>, Error>;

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
        self.concurrent.clear();
        self.pass = None;
        self.multiple = false;
    }

    /// A later canvas in the same pass doesn't supersede an earlier draw. Keep
    /// those waits through the next pass so each surface can resume its request.
    pub(super) fn begin_canvas(&mut self, pass: u64) {
        let Some(previous) = self.pass.replace(pass) else {
            return;
        };
        let keep = if previous == pass {
            self.pending()
        } else {
            self.concurrent.retain(|(seen, _)| *seen == previous);
            // The last surface's task may have finished between passes without
            // that surface having had a chance to draw the result.
            self.multiple
        };
        if keep && let Some(request) = self.current.take() {
            self.concurrent.push((previous, request));
        }
        self.multiple = previous == pass;
    }

    pub(super) fn retire_current(&mut self) {
        self.current = None;
    }

    pub fn pending(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|request| request.task.get().is_none())
    }

    fn outcome(&self) -> Option<&FrameOutcome> {
        self.current.as_ref()?.task.get()
    }

    pub fn rendered(&self) -> Option<&Arc<DisplayFrame>> {
        self.outcome()?.as_ref().ok()
    }

    pub fn error(&self) -> Option<&Error> {
        self.outcome()?.as_ref().err()
    }

    #[cfg(test)]
    pub fn demand(&self) -> Option<&Demand> {
        self.current.as_ref().map(|request| &request.demand)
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

    pub(super) fn request_frame(
        &mut self,
        demand: Demand,
        renderer: Option<Arc<PreviewRenderer>>,
        cx: &Executor<'_>,
    ) -> Option<Arc<DisplayFrame>> {
        let mut previous = Completion::default();
        if !self
            .current
            .as_ref()
            .is_some_and(|current| current.demand.matches(&demand))
        {
            // Different canvases in one pass may need different images at once.
            // Across passes, coalesce edits to an outstanding proxy instead.
            let mut prior = self.current.iter().filter(|_| !self.multiple).chain(
                self.concurrent
                    .iter()
                    .filter(|(seen, _)| Some(*seen) != self.pass)
                    .map(|(_, request)| request),
            );
            if let Some(request) =
                prior.find(|request| request.demand.proxy.same_source(&demand.proxy))
            {
                previous = request.outstanding();
            }
            self.current = self
                .concurrent
                .iter()
                .position(|(_, other)| other.demand.matches(&demand))
                .map(|index| self.concurrent.swap_remove(index).1);
        }
        if renderer.is_none() && self.pending() {
            self.retire_current();
        }
        if self.current.is_none() {
            let task = Self::start(
                &demand,
                renderer?,
                previous.clone(),
                cx,
                #[cfg(test)]
                self.hold_delivery.take(),
            )?;
            self.current = Some(Request {
                demand,
                task,
                previous,
            });
        }
        self.rendered().cloned()
    }

    fn start(
        demand: &Demand,
        renderer: Arc<PreviewRenderer>,
        previous: Completion,
        cx: &Executor<'_>,
        #[cfg(test)] hold_delivery: Option<HeldDeliveryWait>,
    ) -> Option<Task<FrameOutcome>> {
        let demand = demand.clone();
        let prepare = async move {
            previous.wait().await;
            let produced = renderer
                .request_frame(&demand.proxy, demand.frame, demand.capture, demand.target)
                .await;
            #[cfg(test)]
            if let Some(hold) = hold_delivery {
                hold.produced.set(true);
                if matches!(hold.release.await, Ok(Delivery::Panic)) {
                    panic!("injected proxy preparation panic");
                }
            }
            produced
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
            return Some(Task::completed(result));
        }
        let repaint = cx.clone();
        cx.spawn(async move {
            let result = prepare.await;
            report_failure(&result);
            // The host paints on a later turn, after the task has stored its result.
            repaint.request_repaint();
            result
        })
    }
}

fn report_failure(outcome: &FrameOutcome) {
    if let Err(error) = outcome {
        log::warn!(error = error.to_string(); "proxy_preview_failed");
    }
}
