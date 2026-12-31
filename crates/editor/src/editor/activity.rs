use super::{
    ui::{ActivityCancel, FooterActivity, Progress, ProgressContent},
    workspace_input::{WorkspaceBlock, WorkspaceInput},
};
use crate::cancellation::Cancellation;
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const PROMINENCE_DELAY: Duration = Duration::from_millis(300);

pub(super) struct Options {
    title: String,
    modal: bool,
    cancel: Option<Cancel>,
}

struct Cancel {
    label: &'static str,
    status: &'static str,
    signal: Cancellation,
}

impl Options {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            modal: false,
            cancel: None,
        }
    }

    pub fn modal(mut self) -> Self {
        self.modal = true;
        self
    }

    pub fn cancellable(
        mut self,
        label: &'static str,
        status: &'static str,
        signal: Cancellation,
    ) -> Self {
        self.cancel = Some(Cancel {
            label,
            status,
            signal,
        });
        self
    }
}

#[derive(Default)]
struct Registry {
    entries: Mutex<Vec<Weak<Entry>>>,
    context: Mutex<Option<egui::Context>>,
    #[cfg(test)]
    clock: Mutex<Option<Instant>>,
}

impl Registry {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = *self.clock.lock().unwrap() {
            return now;
        }
        Instant::now()
    }

    fn repaint(&self) {
        let context = self.context.lock().unwrap().clone();
        if let Some(context) = context {
            context.request_repaint();
        }
    }
}

struct Entry {
    live: AtomicBool,

    started: Mutex<Instant>,
    modal: bool,
    cancel: Option<Cancel>,
    display: Mutex<Display>,
    registry: Weak<Registry>,
}

struct Display {
    title: String,
    measured: Option<(f32, String)>,
}

impl Entry {
    fn repaint(&self) {
        if let Some(registry) = self.registry.upgrade() {
            registry.repaint();
        }
    }

    fn live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }

    fn elapsed(&self) -> Duration {
        let now = self
            .registry
            .upgrade()
            .map_or_else(Instant::now, |registry| registry.now());
        now.saturating_duration_since(*self.started.lock().unwrap())
    }

    fn cancelling(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|cancel| cancel.signal.is_cancelled())
    }
}

/// Observes live activities without owning their lifetime.
pub(super) struct Activities(std::rc::Rc<Service>);

struct Service {
    registry: Arc<Registry>,
    input: WorkspaceInput,
}

#[derive(Clone)]
pub(super) struct Handle(std::rc::Weak<Service>);

impl Handle {
    pub(super) fn input_available(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|service| !service.input.is_blocked())
    }

    pub(super) fn has_modal(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|service| Activities(service).has_modal())
    }

    pub(super) fn view(&self) -> Option<View> {
        Activities(self.0.upgrade()?).view()
    }

    pub(super) fn start(&self, options: Options) -> Option<Activity> {
        Some(Activities(self.0.upgrade()?).start(options))
    }
}

#[cfg(test)]
impl Default for Activities {
    fn default() -> Self {
        Self::new(WorkspaceInput::default())
    }
}

/// Owns the activity's visible lifetime.
#[must_use = "keep the activity in its workflow scope"]
pub(super) struct Activity {
    entry: Arc<Entry>,
    _workspace: Option<WorkspaceBlock>,
}

/// Workers may report progress without retaining the activity after its owner retires.
#[derive(Clone, Default, Debug)]
pub(super) struct Reporter(Weak<Entry>);

#[cfg(test)]
impl PartialEq for Reporter {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Activities {
    pub fn new(input: WorkspaceInput) -> Self {
        Self(std::rc::Rc::new(Service {
            registry: Arc::default(),
            input,
        }))
    }

    pub(super) fn handle(&self) -> Handle {
        Handle(std::rc::Rc::downgrade(&self.0))
    }

    pub fn set_context(&self, context: &egui::Context) {
        *self.0.registry.context.lock().unwrap() = Some(context.clone());
    }

    pub fn start(&self, options: Options) -> Activity {
        let title = options.title;
        let entry = Arc::new(Entry {
            live: AtomicBool::new(true),

            started: Mutex::new(self.0.registry.now()),
            display: Mutex::new(Display {
                title: String::new(),
                measured: None,
            }),
            modal: options.modal,
            cancel: options.cancel,
            registry: Arc::downgrade(&self.0.registry),
        });
        let mut entries = self.0.registry.entries.lock().unwrap();
        entries.retain(|entry| entry.upgrade().is_some_and(|entry| entry.live()));
        entries.push(Arc::downgrade(&entry));
        drop(entries);
        let block = options.modal.then(|| self.0.input.block());
        let activity = Activity {
            entry,
            _workspace: block,
        };
        activity.status(title);
        self.0.registry.repaint();
        activity
    }

    pub fn view(&self) -> Option<View> {
        // Modal work takes precedence over local feedback; otherwise show the newest activity.
        let entries = self.0.registry.entries.lock().unwrap();
        let mut selected = None;
        for entry in entries.iter().filter_map(Weak::upgrade) {
            if !entry.live() {
                continue;
            }
            if selected.as_ref().is_some_and(|view: &View| view.modal) && !entry.modal {
                continue;
            }
            selected = Reporter(Arc::downgrade(&entry)).view();
        }
        selected
    }

    #[cfg(test)]
    pub fn any(&self, mut matches: impl FnMut(&View) -> bool) -> bool {
        self.0.registry.entries.lock().unwrap().iter().any(|entry| {
            Reporter(entry.clone())
                .view()
                .is_some_and(|view| matches(&view))
        })
    }

    pub fn has_modal(&self) -> bool {
        self.0
            .registry
            .entries
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .any(|entry| entry.live() && entry.modal)
    }

    pub fn modal(&self, context: &egui::Context, id: egui::Id, escape_available: bool) {
        let Some(view) = self.view().filter(|view| view.modal) else {
            return;
        };

        if escape_available
            && context
                .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            && view.cancel_label().is_some()
        {
            view.request_cancel();
        }

        let remaining = PROMINENCE_DELAY.saturating_sub(view.elapsed);
        if !remaining.is_zero() {
            context.request_repaint_after(remaining);
            return;
        }
        if view.presentation().modal(context, id) {
            view.request_cancel();
        }
    }

    #[cfg(test)]
    pub fn freeze_time(&self) {
        *self.0.registry.clock.lock().unwrap() = Some(Instant::now());
    }

    #[cfg(test)]
    pub fn elapse(&self, duration: Duration) {
        for entry in self
            .0
            .registry
            .entries
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
        {
            *entry.started.lock().unwrap() -= duration;
        }
    }
}

impl Activity {
    pub fn reporter(&self) -> Reporter {
        Reporter(Arc::downgrade(&self.entry))
    }
    pub fn status(&self, title: impl Into<String>) {
        self.reporter().status(title);
    }
    pub fn progress(&self, completed: usize, total: usize) {
        self.reporter().progress(completed, total);
    }

    pub async fn cancelled(&self) {
        match &self.entry.cancel {
            Some(cancel) => cancel.signal.wait().await,
            None => std::future::pending().await,
        }
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        // Even a transient observer upgrade cannot extend the owning handle's lifetime.
        self.entry.live.store(false, Ordering::Release);
        self.entry.repaint();
    }
}

impl Reporter {
    fn entry(&self) -> Option<Arc<Entry>> {
        self.0.upgrade().filter(|entry| entry.live())
    }

    pub fn status(&self, title: impl Into<String>) {
        if let Some(entry) = self.entry().filter(|entry| !entry.cancelling()) {
            entry.display.lock().unwrap().title = title.into();
            entry.repaint();
        }
    }

    pub fn indeterminate(&self, title: impl Into<String>) {
        if let Some(entry) = self.entry().filter(|entry| !entry.cancelling()) {
            *entry.display.lock().unwrap() = Display {
                title: title.into(),
                measured: None,
            };
            entry.repaint();
        }
    }

    pub fn progress(&self, completed: usize, total: usize) {
        if let Some(entry) = self.entry().filter(|entry| !entry.cancelling()) {
            // A completed counted phase can still have validation/publication ahead of it.
            entry.display.lock().unwrap().measured = (completed < total).then(|| {
                (
                    completed as f32 / total as f32,
                    format!("{completed} of {total}"),
                )
            });
            entry.repaint();
        }
    }

    pub fn view(&self) -> Option<View> {
        let entry = self.entry()?;
        let display = entry.display.lock().unwrap();
        let cancelling = entry.cancelling();
        Some(View {
            title: if cancelling {
                entry.cancel.as_ref().unwrap().status.into()
            } else {
                display.title.clone()
            },
            measured: if cancelling {
                None
            } else {
                display.measured.clone()
            },
            cancel: entry.cancel.as_ref().map(|cancel| ActivityCancel {
                name: cancel.label,
                enabled: !cancelling,
            }),
            modal: entry.modal,
            elapsed: entry.elapsed(),
            reporter: self.clone(),
        })
    }

    pub fn request_cancel(&self) {
        if let Some(entry) = self.entry()
            && let Some(cancel) = &entry.cancel
        {
            cancel.signal.cancel();
            entry.repaint();
        }
    }
}

pub(super) struct View {
    pub title: String,
    pub measured: Option<(f32, String)>,
    cancel: Option<ActivityCancel<'static>>,
    pub modal: bool,
    elapsed: Duration,
    reporter: Reporter,
}

impl View {
    fn presentation(&self) -> ProgressContent<'_> {
        ProgressContent {
            title: &self.title,
            progress: self.measured.as_ref().map_or(
                Progress::Indeterminate,
                |(fraction, label)| Progress::Measured {
                    fraction: *fraction,
                    label,
                },
            ),
            cancel: self.cancel_label(),
        }
    }

    pub fn request_cancel(&self) {
        self.reporter.request_cancel();
    }

    pub fn cancel_label(&self) -> Option<&'static str> {
        self.cancel
            .filter(|cancel| cancel.enabled)
            .map(|cancel| cancel.name)
    }

    pub fn footer_activity(&self) -> Option<FooterActivity<'_>> {
        (!self.modal).then(|| FooterActivity {
            title: &self.title,
            progress: self.presentation().progress,
            cancel: self.cancel,
        })
    }

    pub fn compact(&self, ui: &mut egui::Ui) {
        if self.modal {
            ui.add(egui::Label::new(&self.title).truncate());
        } else if self.presentation().compact(ui) {
            self.request_cancel();
        }
    }

    pub fn viewer(&self, ui: &mut egui::Ui, canvas: egui::Rect) {
        self.presentation().viewer(ui, canvas);
    }
}

#[cfg(test)]
mod lifecycle_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod modal_tests;
