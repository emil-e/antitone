use super::{
    ui::{FeedbackDialog, Severity},
    workspace_input::{WorkspaceBlock, WorkspaceInput},
};
use futures_channel::oneshot;
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::{Rc, Weak},
    sync::Arc,
};

#[derive(Clone, Debug)]
pub(super) struct Message {
    pub severity: Severity,
    pub title: &'static str,
    pub explanation: Cow<'static, str>,
    pub details: String,
}

impl Message {
    fn presentation(&self) -> FeedbackDialog<'_> {
        FeedbackDialog {
            severity: self.severity,
            title: self.title,
            explanation: &self.explanation,
            details: &self.details,
        }
    }
}

type Paint = Box<dyn FnMut(&egui::Context, bool) -> bool>;

struct Pending {
    paint: Option<Paint>,
    _workspace: WorkspaceBlock,
    #[cfg(test)]
    message: Option<Message>,
}

/// Owns submitted presentation until the user answers; callers own the consequences.
pub(super) struct Dialogs {
    queue: Rc<Queue>,
}

/// A workflow can submit and wait without keeping the display or its dialogs alive.
#[derive(Clone)]
pub(super) struct Handle(Weak<Queue>);

struct Queue {
    input: WorkspaceInput,
    pending: RefCell<VecDeque<Pending>>,
    next: Cell<u64>,
    changed: Arc<event_listener::Event>,
}

impl Drop for Queue {
    fn drop(&mut self) {
        self.changed.notify(usize::MAX);
    }
}

#[cfg(test)]
impl Default for Dialogs {
    fn default() -> Self {
        Self::new(WorkspaceInput::default())
    }
}

impl Dialogs {
    pub fn new(input: WorkspaceInput) -> Self {
        Self {
            queue: Rc::new(Queue {
                input,
                pending: RefCell::default(),
                next: Cell::new(0),
                changed: Arc::default(),
            }),
        }
    }

    pub fn handle(&self) -> Handle {
        Handle(Rc::downgrade(&self.queue))
    }

    pub fn show<R: 'static>(
        &mut self,
        present: impl FnMut(&egui::Context, egui::Id, bool) -> Option<R> + 'static,
    ) -> oneshot::Receiver<R> {
        self.handle().show(present)
    }

    pub fn report(&mut self, message: Message) -> oneshot::Receiver<()> {
        self.handle().report(message)
    }

    pub fn is_open(&self) -> bool {
        !self.queue.pending.borrow().is_empty()
    }

    pub fn paint(&mut self, context: &egui::Context, escape: bool) {
        // Keep the front slot and its input block while presentation, answer delivery
        // and captured destructors can reenter the queue.
        let pending = &self.queue.pending;
        let Some(mut paint) = pending
            .borrow_mut()
            .front_mut()
            .and_then(|dialog| dialog.paint.take())
        else {
            return;
        };
        if !paint(context, escape) {
            pending.borrow_mut()[0].paint = Some(paint);
            return;
        }

        drop(paint);
        let answered = pending.borrow_mut().pop_front();
        drop(answered);
        self.queue.changed.notify(usize::MAX);
        context.request_repaint();
    }

    #[cfg(test)]
    pub fn message(&self) -> Option<Message> {
        self.queue.pending.borrow().front()?.message.clone()
    }
}

impl Handle {
    pub fn report(&self, message: Message) -> oneshot::Receiver<()> {
        log::warn!(title = message.title, error = message.details.as_str(); "operation_failed");
        #[cfg(test)]
        let observed = message.clone();
        self.submit(
            move |context, id, escape| {
                message
                    .presentation()
                    .show(context, id, escape)
                    .then_some(())
            },
            #[cfg(test)]
            Some(observed),
        )
    }

    /// Submission is immediate. Dropping the response only abandons the continuation.
    /// A retired display returns a closed receiver.
    pub fn show<R: 'static>(
        &self,
        present: impl FnMut(&egui::Context, egui::Id, bool) -> Option<R> + 'static,
    ) -> oneshot::Receiver<R> {
        self.submit(
            present,
            #[cfg(test)]
            None,
        )
    }

    fn submit<R: 'static>(
        &self,
        mut present: impl FnMut(&egui::Context, egui::Id, bool) -> Option<R> + 'static,
        #[cfg(test)] message: Option<Message>,
    ) -> oneshot::Receiver<R> {
        let (send, receive) = oneshot::channel();
        // Blocking input can request a repaint. Do not retain the queue across callbacks.
        let Some(input) = self.0.upgrade().map(|queue| queue.input.clone()) else {
            return receive;
        };
        let workspace = input.block();
        let Some(queue) = self.0.upgrade() else {
            return receive;
        };

        let id = egui::Id::new("dialog").with(queue.next.get());
        queue.next.set(queue.next.get() + 1);
        let mut send = Some(send);
        let pending = Pending {
            _workspace: workspace,
            paint: Some(Box::new(move |context, escape| {
                let Some(answer) = present(context, id, escape) else {
                    return false;
                };
                let _ = send.take().unwrap().send(answer);
                true
            })),
            #[cfg(test)]
            message,
        };
        queue.pending.borrow_mut().push_back(pending);
        let changed = queue.changed.clone();
        drop(queue);
        changed.notify(usize::MAX);
        receive
    }

    /// Wait for the entire queue to drain, or return None if the display retires.
    pub async fn wait_for_dialogs(&self) -> Option<()> {
        loop {
            let changed = {
                let queue = self.0.upgrade()?;
                if queue.pending.borrow().is_empty() {
                    return Some(());
                }
                queue.changed.listen()
            };
            changed.await;
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;
