//! Original-sample tool reconstruction, independent of normal working-view acceptance.
use crate::application::{Executor, Task};
use crate::editor::*;
use crate::rendering::preview::{DisplayFrame, PhotographRequest, PreviewRenderer};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

const DEBOUNCE: Duration = Duration::from_millis(250);

type Outcome = Result<Option<Arc<DisplayFrame>>, String>;

#[derive(Clone)]
pub(in crate::editor) struct Demand {
    pub capture: PhotographRequest,
    pub target: OutputTarget,
    pub view: ViewRequest,
    pub composition: Composition,
    pub source: Arc<DevelopedSource>,
}

impl PartialEq for Demand {
    fn eq(&self, other: &Self) -> bool {
        self.source.identity() == other.source.identity()
            && self.view == other.view
            && self.composition == other.composition
            && self.target == other.target
            && self.capture == other.capture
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

    pub fn request(&self) -> Option<Arc<Demand>> {
        let demand = self.wanted.as_ref()?;
        let can_start = self.task.is_none() || matches!(self.outcome(), Some(Ok(None)));
        if !can_start || self.last_edit.elapsed() < DEBOUNCE {
            return None;
        }
        Some(demand.clone())
    }

    pub fn request_with<'scope>(
        &mut self,
        renderer: Option<&Arc<PreviewRenderer>>,
        status: &mut String,
        context: &egui::Context,
        executor: &Executor<'scope>,
        report: impl FnOnce(String) + 'scope,
    ) {
        if let Some(demand) = self.request() {
            self.task = Some(
                Self::start(demand, renderer, executor, report).unwrap_or_else(|error| {
                    *status = format!("Original view failed: {error}");
                    Task::completed(Err(error))
                }),
            );
        }
        if matches!(self.outcome(), None | Some(Ok(None))) {
            context.request_repaint_after(Duration::from_millis(50));
        }
    }

    pub(in crate::editor) async fn prepare(
        demand: Arc<Demand>,
        renderer: Arc<PreviewRenderer>,
    ) -> Outcome {
        let reconstruct = renderer
            .original_view(&demand.source, &demand.capture, demand.target, demand.view)
            .await
            .map_err(|error| error.to_string())?;
        crate::background::run(reconstruct)
            .await
            .map_err(|_| "Original reconstruction worker panicked".to_owned())?
            .map_err(|error| error.to_string())
    }

    fn start<'scope>(
        demand: Arc<Demand>,
        renderer: Option<&Arc<PreviewRenderer>>,
        executor: &Executor<'scope>,
        report: impl FnOnce(String) + 'scope,
    ) -> Result<Task<Outcome>, String> {
        let renderer = renderer
            .cloned()
            .ok_or_else(|| "Original reconstruction services unavailable".to_owned())?;
        let repaint = executor.clone();
        executor
            .spawn(async move {
                let outcome = Self::prepare(demand, renderer).await;
                // Retirement drops the task. Reaching this UI-thread tail means the
                // owner still wants the result; there is no await before publication.
                if let Err(error) = &outcome {
                    report(format!("Original view failed: {error}"));
                } else {
                    repaint.request_repaint();
                }
                outcome
            })
            .ok_or_else(|| "Application stopped".to_owned())
    }
}
