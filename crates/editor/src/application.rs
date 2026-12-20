//! Scoped UI-thread execution with borrowed access to application state.
use async_executor::LocalExecutor;
use std::{
    cell::{OnceCell, RefCell},
    future::{Future, pending},
    pin::Pin,
    rc::{Rc, Weak},
    sync::Arc,
    task::{Context, Wake, Waker},
};

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod context_tests;

type Repaint = Arc<dyn Fn() + Send + Sync>;

struct HostWake(Box<dyn Fn() + Send + Sync>);

impl Wake for HostWake {
    fn wake(self: Arc<Self>) {
        (self.0)();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        (self.0)();
    }
}

/// The host drives local workflows outside painting. Borrowed inputs and state
/// must outlive this executor; blocking/domain services retain their own policy.
pub struct Application<'scope> {
    runner: Option<Pin<Box<dyn Future<Output = ()> + 'scope>>>,
    executor: Option<Rc<LocalExecutor<'scope>>>,
    waker: Waker,
    repaint: Repaint,
}

impl<'scope> Application<'scope> {
    pub fn new(
        wake: impl Fn() + Send + Sync + 'static,
        repaint: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let executor = Rc::new(LocalExecutor::new());
        let running = executor.clone();
        let mut application = Self {
            runner: Some(Box::pin(async move { running.run(pending()).await })),
            executor: Some(executor),
            waker: Waker::from(Arc::new(HostWake(Box::new(wake)))),
            repaint: Arc::new(repaint),
        };
        // Install the host waker before it can sleep or receive the first task.
        application.drive();
        application
    }

    /// The slot permits deferred native initialization. Initialize it before
    /// driving spawned tasks, and retire execution before taking the state out.
    pub fn access<T: 'scope>(&self, state: &'scope RefCell<Option<T>>) -> UiContext<'scope, T> {
        UiContext {
            state: Some(state),
            executor: self.executor(),
        }
    }

    pub(crate) fn executor(&self) -> Executor<'scope> {
        Executor {
            local: self
                .executor
                .as_ref()
                .map(Rc::downgrade)
                .unwrap_or_default(),
            repaint: Arc::downgrade(&self.repaint),
            #[cfg(test)]
            render_only: false,
        }
    }

    /// Poll one cooperative executor turn. The waker schedules another host
    /// event when needed; suspended tasks do not require redraws or a timer.
    pub fn drive(&mut self) {
        if let Some(runner) = &mut self.runner {
            let result = runner.as_mut().poll(&mut Context::from_waker(&self.waker));
            debug_assert!(result.is_pending());
        }
    }

    pub fn close(&mut self) {
        // Release the runner's executor reference too, destroying local futures
        // on this thread before the host retires application/window/GPU state.
        self.runner = None;
        self.executor = None;
    }
}

impl Drop for Application<'_> {
    fn drop(&mut self) {
        self.close();
    }
}

/// Owns an output and any workflow producing it. Dropping it cancels the pending
/// continuation, not synchronous work already running on a worker.
#[must_use = "dropping the task cancels any pending continuation"]
pub struct Task<T> {
    state: TaskState<T>,
}

enum TaskState<T> {
    Completed(T),
    Spawned {
        work: async_executor::Task<()>,
        output: Rc<OnceCell<T>>,
    },
}

impl<T> Task<T> {
    /// Hold an immediately available output without scheduling work.
    pub fn completed(output: T) -> Self {
        Self {
            state: TaskState::Completed(output),
        }
    }

    /// A normally completed result, without driving the executor or consuming it.
    pub fn get(&self) -> Option<&T> {
        match &self.state {
            TaskState::Completed(output) => Some(output),
            TaskState::Spawned { output, .. } => output.get(),
        }
    }

    /// Mutate a completed result through its sole task owner.
    pub(crate) fn get_mut(&mut self) -> Option<&mut T> {
        match &mut self.state {
            TaskState::Completed(output) => Some(output),
            TaskState::Spawned { output, .. } => Rc::get_mut(output)?.get_mut(),
        }
    }

    pub fn is_finished(&self) -> bool {
        match &self.state {
            TaskState::Completed(_) => true,
            TaskState::Spawned { work, .. } => work.is_finished(),
        }
    }

    /// Wait for and consume the result from within another workflow.
    pub async fn join(self) -> T {
        match self.state {
            TaskState::Completed(output) => output,
            TaskState::Spawned { work, output } => {
                work.await;
                Rc::into_inner(output)
                    .and_then(OnceCell::into_inner)
                    .expect("joined task produced its output")
            }
        }
    }

    /// Let any pending workflow continue without retaining its output.
    pub fn detach(self) {
        if let TaskState::Spawned { work, .. } = self.state {
            work.detach();
        }
    }
}

/// Schedules local work without granting access to any application model.
/// Only the application owns the executor; closing it also retires these handles.
#[derive(Clone)]
pub(crate) struct Executor<'scope> {
    local: Weak<LocalExecutor<'scope>>,
    repaint: std::sync::Weak<dyn Fn() + Send + Sync>,
    #[cfg(test)]
    render_only: bool,
}

impl<'scope> Executor<'scope> {
    pub(crate) fn is_open(&self) -> bool {
        self.local.strong_count() != 0
    }

    pub(crate) fn request_repaint(&self) {
        if self.is_open()
            && let Some(repaint) = self.repaint.upgrade()
        {
            repaint();
        }
    }

    pub(crate) fn spawn<R: 'scope>(
        &self,
        future: impl Future<Output = R> + 'scope,
    ) -> Option<Task<R>> {
        #[cfg(test)]
        assert!(
            !self.render_only,
            "workflow input requires a live application fixture"
        );
        let executor = self.local.upgrade()?;
        let output = Rc::new(OnceCell::new());
        let publish_to = Rc::downgrade(&output);
        let work = executor.spawn(async move {
            let result = future.await;
            if let Some(output) = publish_to.upgrade() {
                assert!(output.set(result).is_ok(), "a task produces one output");
            }
        });
        Some(Task {
            state: TaskState::Spawned { work, output },
        })
    }
}

/// Borrowed UI-thread state access, task spawning and update notification.
/// Use the existing mutable model during synchronous UI, and short context
/// transactions in continuations; overlapping transactions still panic.
pub struct UiContext<'scope, T> {
    state: Option<&'scope RefCell<Option<T>>>,
    executor: Executor<'scope>,
}

impl<'scope, T: 'scope> UiContext<'scope, T> {
    fn state(&self) -> &'scope RefCell<Option<T>> {
        self.state
            .expect("workflow input requires a live application fixture")
    }

    pub fn read<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        let state = self.state().borrow();
        read(state.as_ref().expect("application initialized"))
    }

    /// Notify after releasing the borrow, including successful no-op updates.
    /// Reads are silent; this is not field-level change detection.
    pub fn update<R>(&self, update: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.state();
        let _executor = self.executor.local.upgrade()?;
        let result = self.with_mut(update);
        self.request_repaint();
        Some(result)
    }

    /// Schedule a paint for feature-owned state without borrowing the application model.
    pub(crate) fn request_repaint(&self) {
        self.executor.request_repaint();
    }

    /// Defer the factory itself until the host polls outside the UI borrow.
    /// Completing a task stores its output but does not request repaint.
    pub fn spawn<R, F, Fut>(&self, body: F) -> Option<Task<R>>
    where
        R: 'scope,
        F: FnOnce(UiContext<'scope, T>) -> Fut + 'scope,
        Fut: Future<Output = R> + 'scope,
    {
        self.state();
        let cx = self.clone();
        self.executor.spawn(async move { body(cx).await })
    }

    pub(crate) fn executor(&self) -> Executor<'scope> {
        self.executor.clone()
    }

    // Controller/layout tests have no application state or execution. Starting
    // work through this context is a test error, not a fake closed executor.
    #[cfg(test)]
    pub(crate) fn render_only() -> Self {
        Self {
            state: None,
            executor: Executor {
                local: Weak::new(),
                repaint: std::sync::Weak::<fn()>::new(),
                render_only: true,
            },
        }
    }

    /// Bind another independently owned state cell in the same execution scope.
    pub fn for_state<U: 'scope>(&self, state: &'scope RefCell<Option<U>>) -> UiContext<'scope, U> {
        self.state();
        UiContext {
            state: Some(state),
            executor: self.executor.clone(),
        }
    }

    // Host callbacks already control repaint delivery. They use the same short
    // borrowing boundary without turning every presentation pass into a redraw.
    pub(crate) fn with_mut<R>(&self, update: impl FnOnce(&mut T) -> R) -> R {
        let mut state = self.state().borrow_mut();
        update(state.as_mut().expect("application initialized"))
    }
}

impl<T> Clone for UiContext<'_, T> {
    fn clone(&self) -> Self {
        Self {
            state: self.state,
            executor: self.executor.clone(),
        }
    }
}
