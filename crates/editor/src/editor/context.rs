//! Common UI services. A workflow keeps the same handles across awaits;
//! photographic dependencies travel separately with the feature.
use super::{Activities, Activity, ActivityOptions, activity, dialogs, status};
use crate::application::{Executor, Task};
use futures_channel::oneshot;

#[derive(Clone)]
pub(super) struct Context<'scope> {
    executor: Executor<'scope>,
    activities: activity::Handle,
    dialogs: dialogs::Handle,
    status: status::Handle,
}

impl<'scope> Context<'scope> {
    pub(super) fn new(
        executor: Executor<'scope>,
        activities: &Activities,
        dialogs: &dialogs::Dialogs,
        status: &status::Status,
    ) -> Self {
        Self {
            executor,
            activities: activities.handle(),
            dialogs: dialogs.handle(),
            status: status.handle(),
        }
    }

    pub(super) fn executor(&self) -> Executor<'scope> {
        self.executor.clone()
    }

    pub(super) fn status(&self, message: impl Into<String>) {
        if self.executor.is_open() {
            self.status.set(message);
            self.request_repaint();
        }
    }

    pub(super) fn status_handle(&self) -> status::Handle {
        self.status.clone()
    }

    pub(super) fn activities(&self) -> activity::Handle {
        self.activities.clone()
    }

    pub(super) fn input_available(&self) -> bool {
        self.executor.is_open() && self.activities.input_available()
    }

    pub(super) fn has_modal(&self) -> bool {
        self.activities.has_modal()
    }

    pub(super) fn activity(&self, options: ActivityOptions) -> Option<Activity> {
        if !self.executor.is_open() {
            return None;
        }
        self.activities.start(options)
    }

    pub(super) fn dialog<R: 'static>(
        &self,
        present: impl FnMut(&egui::Context, egui::Id, bool) -> Option<R> + 'static,
    ) -> oneshot::Receiver<R> {
        if !self.executor.is_open() {
            return oneshot::channel().1;
        }
        let answer = self.dialogs.show(present);
        self.request_repaint();
        answer
    }

    pub(super) fn report(&self, message: dialogs::Message) {
        if self.executor.is_open() {
            drop(self.dialogs.report(message));
            self.request_repaint();
        }
    }

    pub(super) async fn wait_for_dialogs(&self) -> Option<()> {
        self.dialogs.wait_for_dialogs().await?;
        self.executor.is_open().then_some(())
    }

    pub(super) fn request_repaint(&self) {
        self.executor.request_repaint();
    }

    pub(super) fn spawn<R: 'scope>(
        &self,
        body: impl AsyncFnOnce(Self) -> R + 'scope,
    ) -> Option<Task<R>> {
        let cx = self.clone();
        self.executor.spawn(async move { body(cx).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{application::Application, editor::workspace_input::WorkspaceInput};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn one_context_spawns_nested_work_and_reports_across_await_without_a_model() {
        let paints = Arc::new(AtomicUsize::new(0));
        let observed = paints.clone();
        let mut app = Application::new(
            || {},
            move || {
                observed.fetch_add(1, Ordering::SeqCst);
            },
        );
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = dialogs::Dialogs::new(input.clone());
        let status = status::Status::default();
        let cx = Context::new(app.executor(), &activities, &dialogs, &status);
        let (send, receive) = oneshot::channel::<String>();
        cx.status("Waiting");
        let task = cx
            .spawn(async move |cx| {
                let message = receive.await.unwrap();
                let child = cx
                    .spawn(async move |cx| {
                        cx.status(message);
                        42
                    })
                    .unwrap();
                child.join().await
            })
            .unwrap();
        app.drive();
        assert_eq!(status.get(), "Waiting");
        status.set("Intervening edit");
        send.send("Complete".into()).unwrap();
        app.drive();
        assert_eq!(task.get(), Some(&42));
        assert_eq!(status.get(), "Complete");
        assert_eq!(paints.load(Ordering::SeqCst), 2);

        app.close();
        assert!(
            cx.spawn(async |_| panic!("retired workflow entered"))
                .is_none()
        );
        cx.status("Closed");
        assert!(
            cx.activity(ActivityOptions::new("Closed").modal())
                .is_none()
        );
        assert!(cx.dialog::<()>(|_, _, _| panic!()).try_recv().is_err());
        assert!(!input.is_blocked());
        assert_eq!(status.get(), "Complete");
        assert_eq!(paints.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn retaining_a_context_does_not_keep_presenters_or_input_reservations_alive() {
        let app = Application::new(|| {}, || {});
        let input = WorkspaceInput::default();
        let (cx, mut answer) = {
            let activities = Activities::new(input.clone());
            let dialogs = dialogs::Dialogs::new(input.clone());
            let status = status::Status::default();
            let cx = Context::new(app.executor(), &activities, &dialogs, &status);
            let answer = cx.dialog::<()>(|_, _, _| None);
            assert!(input.is_blocked());
            (cx, answer)
        };
        assert!(answer.try_recv().is_err());
        assert!(!input.is_blocked());

        assert!(
            cx.activity(ActivityOptions::new("Departed").modal())
                .is_none()
        );
        assert!(!input.is_blocked());
    }
}
