//! Original-sample tool reconstruction, independent of normal working-view acceptance.
use crate::application::Task;
use crate::editor::*;
use crate::rendering::preview::{DisplayFrame, PhotographRequest};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

const DEBOUNCE: Duration = Duration::from_millis(250);

type Outcome = Result<Option<Arc<DisplayFrame>>, String>;

#[derive(Clone, PartialEq)]
pub(in crate::editor) struct Demand {
    pub capture: PhotographRequest,
    pub target: OutputTarget,
    pub view: ViewRequest,
    pub composition: Composition,
    pub source: source::Context,
}

pub(in crate::editor) struct Request {
    pub demand: Arc<Demand>,
}

impl Request {
    pub async fn prepare(self, services: source::Services) -> Outcome {
        let demand = self.demand;
        demand.source.correction.clone().acquire().await?;
        crate::background::run(move |stop| {
            if stop.is_cancelled() {
                return Ok(None);
            }
            services.display.reconstruct_original(
                &demand.source.source,
                &demand.capture,
                demand.target,
                demand.view,
                || stop.is_cancelled(),
            )
        })
        .await
        .map_err(|_| "Original reconstruction worker panicked".to_owned())?
        .map_err(|error: crate::Error| error.to_string())
    }
}

pub(in crate::editor) struct OriginalView {
    pub wanted: Option<Arc<Demand>>,
    pub task: Option<Task<Outcome>>,
    pub last_edit: std::time::Instant,
}

impl Default for OriginalView {
    fn default() -> Self {
        Self {
            wanted: None,
            task: None,
            last_edit: std::time::Instant::now(),
        }
    }
}

impl OriginalView {
    pub fn observe(&mut self, demand: Demand) {
        if self.wanted.as_deref() != Some(&demand) {
            self.leave();
            self.wanted = Some(Arc::new(demand));
            self.last_edit = std::time::Instant::now();
        }
    }

    pub fn leave(&mut self) {
        self.task = None;
        self.wanted = None;
    }

    fn outcome(&self) -> Option<&Outcome> {
        self.task.as_ref()?.get()
    }

    pub fn rendered(&self) -> Option<Arc<DisplayFrame>> {
        self.outcome()?.as_ref().ok()?.clone()
    }

    #[cfg(test)]
    pub fn settled(&self) -> Option<(ViewRequest, Arc<DisplayFrame>)> {
        Some((self.wanted.as_ref()?.view, self.rendered()?))
    }

    #[cfg(test)]
    pub fn refining(&self) -> bool {
        self.task.is_some() && self.outcome().is_none()
    }

    #[cfg(test)]
    pub fn failed(&self) -> bool {
        self.outcome().is_some_and(Result::is_err)
    }

    pub fn request(&self) -> Option<Request> {
        let demand = self.wanted.as_ref()?;
        let can_start = self.task.is_none() || matches!(self.outcome(), Some(Ok(None)));
        if !can_start || self.last_edit.elapsed() < DEBOUNCE {
            return None;
        }
        Some(Request {
            demand: demand.clone(),
        })
    }

    pub fn request_with(
        &mut self,
        services: Option<&source::Services>,
        status: &mut String,
        context: &egui::Context,
        cx: &UiContext<'_, Editor>,
    ) {
        if let Some(request) = self.request() {
            self.task = Some(Self::start(request, services, cx).unwrap_or_else(|error| {
                *status = format!("Original view failed: {error}");
                Task::completed(Err(error))
            }));
        }
        if matches!(self.outcome(), None | Some(Ok(None))) {
            context.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn start(
        request: Request,
        services: Option<&source::Services>,
        cx: &UiContext<'_, Editor>,
    ) -> Result<Task<Outcome>, String> {
        let services = services
            .cloned()
            .ok_or_else(|| "Original reconstruction services unavailable".to_owned())?;
        cx.spawn(move |cx| async move {
            let outcome = request.prepare(services).await;
            // Retirement drops the task. Reaching this UI-thread tail means the
            // owner still wants the result; there is no await before publication.
            if let Err(error) = &outcome {
                cx.update(|editor| editor.status = format!("Original view failed: {error}"));
            } else {
                cx.request_repaint();
            }
            outcome
        })
        .ok_or_else(|| "Application stopped".to_owned())
    }
}

impl Editor {
    pub(in crate::editor) fn observe_original(&mut self, demand: Option<Demand>) {
        match demand {
            Some(demand) => self.active_canvas_mut().original.observe(demand),
            None => self.active_canvas_mut().original.leave(),
        }
    }

    pub(in crate::editor) fn request_original(
        &mut self,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) {
        self.document.visit.canvas.original.request_with(
            self.source_services.as_ref(),
            &mut self.status,
            context,
            cx,
        );
    }
}
