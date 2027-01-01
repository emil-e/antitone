//! Document-owned region preparation, awaited independently by feature actions.
#[cfg(test)]
use super::ActivityReporter;
use super::{
    ActivityOptions,
    context::Context,
    editing::session::{Editing, Reader},
    source_sampling::Sampler,
};
use crate::{
    application::Task,
    cancellation::Cancellation,
    capture::CaptureProvider,
    spatial_metadata::{Metadata, Request, Store},
};
use futures_channel::oneshot;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

pub(super) mod preparation;

#[cfg(test)]
mod tests;

pub(super) const CANCELLED: &str = "Region preparation cancelled; accepted edits unchanged";

/// The document alone retains the producer, including when its last waiter leaves.
pub(super) struct Service(Rc<State>);

struct State {
    reader: Reader,
    sampler: Sampler,
    captures: RefCell<Option<Arc<dyn CaptureProvider>>>,
    store: RefCell<Store>,
    pending: RefCell<Option<Pending>>,
    #[cfg(test)]
    reply: RefCell<Option<Reply>>,
}

struct Pending {
    #[cfg(test)]
    activity: ActivityReporter,
    cancelled: Cancellation,
    completion: Vec<oneshot::Sender<Arc<Metadata>>>,
    _task: Task<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.cancel();
    }
}

impl Service {
    pub(super) fn new(
        editing: &Editing,
        sampler: Sampler,
        captures: Option<Arc<dyn CaptureProvider>>,
    ) -> Self {
        let metadata = (*editing.accepted().spatial_metadata).clone();
        Self(Rc::new(State {
            reader: editing.reader(),
            sampler,
            captures: RefCell::new(captures),
            store: RefCell::new(Store::restored(metadata)),
            pending: RefCell::default(),
            #[cfg(test)]
            reply: RefCell::default(),
        }))
    }

    pub(super) fn ready(&self) -> Arc<Metadata> {
        self.0.store.borrow().ready()
    }

    pub(super) fn cancel(&self) -> bool {
        self.0.cancel()
    }

    /// Use the same provider as the viewer. Acquisition already wraps it in
    /// the document cache; wrapping again could join our own in-flight load.
    pub(super) fn set_captures(&self, captures: Option<Arc<dyn CaptureProvider>>) {
        self.0.captures.replace(captures);
    }

    pub(super) fn handle(&self) -> Regions {
        Regions {
            state: Rc::downgrade(&self.0),
        }
    }
}

/// Consumers can request regions, but cannot publish or retire another producer.
#[derive(Clone)]
pub(super) struct Regions {
    state: Weak<State>,
}

/// A review only needs to observe the current evidence, not request more work.
#[derive(Clone)]
pub(super) struct Evidence(Weak<State>);

impl Evidence {
    pub(super) fn ready(&self) -> Option<Arc<Metadata>> {
        Some(self.0.upgrade()?.store.borrow().ready())
    }
}

impl Regions {
    pub(super) fn evidence(&self) -> Evidence {
        Evidence(self.state.clone())
    }

    /// Admission is synchronous. Dropping the returned future abandons only this request.
    pub(super) fn prepare<'scope>(
        &self,
        cx: &Context<'scope>,
    ) -> Option<impl Future<Output = Option<Arc<Metadata>>> + use<'scope>> {
        self.prepare_with_cancel(cx, Cancellation::default())
    }

    /// Explicit cancellation controls only the preparation this caller starts.
    /// Joining an existing job or dropping the waiter never cancels that job.
    pub(super) fn prepare_with_cancel<'scope>(
        &self,
        cx: &Context<'scope>,
        cancelled: Cancellation,
    ) -> Option<impl Future<Output = Option<Arc<Metadata>>> + use<'scope>> {
        let receive = self.request(cx, cancelled)?;
        let owner = self.state.clone();
        let cx = cx.clone();
        Some(async move {
            let metadata = receive.await.ok()?;
            cx.wait_for_dialogs().await?;
            let state = owner.upgrade()?;
            let ready = state.store.borrow().ready();
            let current = state.reader.accepted().ok()?;
            if Arc::ptr_eq(&ready, &metadata)
                && metadata.matches_inputs(&current.project, &current.spatial_inputs())
            {
                Some(metadata)
            } else {
                cx.status("Regions no longer match the supporting inputs");
                None
            }
        })
    }

    fn request(
        &self,
        cx: &Context<'_>,
        cancelled: Cancellation,
    ) -> Option<oneshot::Receiver<Arc<Metadata>>> {
        let state = self.state.upgrade()?;
        let current = state.reader.accepted().ok()?;
        let (send, receive) = oneshot::channel();
        if let Some(pending) = state.pending.borrow_mut().as_mut() {
            pending.completion.push(send);
            return Some(receive);
        }
        if cx.has_modal() {
            return None;
        }

        let ready = state.store.borrow().ready();
        if ready.matches_inputs(&current.project, &current.spatial_inputs()) {
            let _ = send.send(ready);
            return Some(receive);
        }

        let options = ActivityOptions::new("Loading photos…").modal().cancellable(
            "Cancel region preparation",
            "Cancelling region preparation…",
            cancelled.clone(),
        );
        let activity = cx.activity(options)?;
        let request = state.store.borrow_mut().begin()?;
        let progress = activity.reporter();
        #[cfg(test)]
        let reporter = progress.clone();
        cx.status("Preparing film and picture regions…");

        let owner = self.state.clone();
        let captures = state.captures.borrow().clone();
        let sampler = state.sampler.clone();
        let detection = cancelled.clone();
        let retire = cancelled.cancel_on_drop();
        #[cfg(test)]
        let programmed = state.reply.take();
        let work = async move {
            #[cfg(test)]
            if let Some(programmed) = programmed {
                return programmed
                    .await
                    .unwrap_or_else(|_| Err("Programmed preparation dropped".into()));
            }
            let captures = captures.ok_or_else(|| "Source provider unavailable".to_owned())?;
            preparation::prepare(
                current,
                captures,
                sampler,
                detection,
                move |phase| match phase {
                    preparation::Progress::Loading { completed, total } => {
                        progress.progress(completed, total);
                    }
                    preparation::Progress::Detecting => {
                        progress.indeterminate("Detecting film and picture regions…");
                    }
                },
            )
            .await
            .map_err(|error| error.to_string())
        };
        let stop = cancelled.clone();
        let task = cx.spawn(async move |cx| {
            let _retire = retire;
            // Prefer a cancellation already requested when the result becomes ready.
            let cancel = async {
                stop.wait().await;
                None
            };
            let result = futures_lite::future::or(cancel, async { Some(work.await) }).await;
            let Some(owner) = owner.upgrade() else { return };
            let feedback = match result {
                Some(result) => owner.finish(request, result).err(),
                None => owner.cancel().then(|| CANCELLED.to_owned()),
            };
            drop(owner);
            drop(activity);
            if let Some(message) = feedback
                && !cx.has_modal()
            {
                cx.status(message);
            } else {
                cx.request_repaint();
            }
        });
        if let Some(task) = task {
            state.pending.replace(Some(Pending {
                #[cfg(test)]
                activity: reporter,
                cancelled,
                completion: vec![send],
                _task: task,
            }));
        } else {
            state.store.borrow_mut().cancel();
            cx.status("Regions unavailable: Application stopped; accepted edits unchanged");
        }
        Some(receive)
    }
}

impl State {
    fn cancel(&self) -> bool {
        if let Some(_pending) = self.pending.take() {
            self.store.borrow_mut().cancel();
            true
        } else {
            false
        }
    }

    fn finish(
        &self,
        request: Request,
        result: Result<Option<Metadata>, String>,
    ) -> Result<(), String> {
        let Some(mut pending) = self.pending.take() else {
            return Ok(());
        };
        let Ok(current) = self.reader.accepted() else {
            self.store.borrow_mut().cancel();
            return Ok(());
        };
        let result = result
            .and_then(|metadata| metadata.ok_or_else(|| "Region preparation cancelled".to_owned()));
        let metadata = match result {
            Ok(metadata) => metadata,
            Err(error) => {
                self.store.borrow_mut().cancel();
                return Err(format!(
                    "Regions unavailable: {error}; accepted edits unchanged"
                ));
            }
        };
        // Editing preserves each registration across Save As. Compare the full roll's
        // registered files and frame geometry without resolving locators on the UI thread.
        let inputs = current.spatial_inputs();
        let published = self
            .store
            .borrow_mut()
            .publish(request, metadata, &current.project, &inputs)
            .unwrap_or(false);
        if !published {
            return Err("Regions discarded: source inputs changed".into());
        }
        let ready = self.store.borrow().ready();
        for completion in pending.completion.drain(..) {
            let _ = completion.send(ready.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
type Reply = oneshot::Receiver<Result<Option<Metadata>, String>>;

#[cfg(test)]
impl Service {
    pub(super) fn preparing(&self) -> bool {
        self.0.pending.borrow().is_some()
    }

    pub(super) fn activity(&self) -> Option<ActivityReporter> {
        self.0
            .pending
            .borrow()
            .as_ref()
            .map(|pending| pending.activity.clone())
    }

    fn cancellation(&self) -> Option<Cancellation> {
        self.0
            .pending
            .borrow()
            .as_ref()
            .map(|pending| pending.cancelled.clone())
    }

    pub(super) fn set_reply(&self, reply: Reply) {
        self.0.reply.replace(Some(reply));
    }

    pub(super) fn has_reply(&self) -> bool {
        self.0.reply.borrow().is_some()
    }

    pub(super) fn store(&self) -> std::cell::RefMut<'_, Store> {
        self.0.store.borrow_mut()
    }
}
