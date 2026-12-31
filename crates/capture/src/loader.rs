//! Joined sensor decodes, independent of optional retention. Two workers can
//! overlap distinct captures. Only one can be inside the serialized SDK; the
//! other remains available for LibRaw rather than blocking on the SDK lock.
use crate::{CaptureKey, CaptureProvider, Error, LoadedCapture};
use antitone_raw::capture::Decode;
use futures_channel::oneshot;
use std::sync::{Arc, Condvar, Mutex, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Foreground,
    Visible,
    Eager,
}

type Completion = Result<Arc<LoadedCapture>, Error>;

struct Consumer {
    id: u64,
    priority: Priority,
    send: oneshot::Sender<Completion>,
}

enum Stage {
    Queued,
    Identifying,
    Ready(Decode),
    Decoding { sdk: bool },
}

struct Task {
    key: Arc<CaptureKey>,
    stage: Stage,
    consumers: Vec<Consumer>,
}

impl Task {
    fn priority(&self) -> Option<Priority> {
        self.consumers.iter().map(|c| c.priority).min()
    }
}

#[derive(Default)]
struct State {
    tasks: Vec<Task>,
    // Discover completed leases even before a cache wrapper publishes the result.
    live: Vec<(Arc<CaptureKey>, Weak<LoadedCapture>)>,
    next: u64,
    closed: bool,
}

enum Work {
    Identify,
    Decode(Decode, usize),
}

impl State {
    fn select(&mut self) -> Option<(Arc<CaptureKey>, Work)> {
        let foreground = self
            .tasks
            .iter()
            .any(|task| task.priority() == Some(Priority::Foreground));
        let sdk_busy = self
            .tasks
            .iter()
            .any(|task| matches!(task.stage, Stage::Decoding { sdk: true }));
        let share = 1 + self
            .tasks
            .iter()
            .filter(|task| matches!(task.stage, Stage::Decoding { sdk: false }))
            .count();
        let task = self
            .tasks
            .iter_mut()
            .filter_map(|task| {
                let priority = task.priority()?;
                if foreground && priority != Priority::Foreground {
                    return None;
                }
                match &task.stage {
                    Stage::Queued => Some((priority, task)),
                    Stage::Ready(decode) if !decode.uses_sdk() || !sdk_busy => {
                        Some((priority, task))
                    }
                    _ => None,
                }
            })
            .min_by_key(|(priority, _)| *priority)?
            .1;
        let work = match std::mem::replace(&mut task.stage, Stage::Identifying) {
            Stage::Queued => Work::Identify,
            Stage::Ready(decode) => {
                task.stage = Stage::Decoding {
                    sdk: decode.uses_sdk(),
                };
                Work::Decode(decode, share)
            }
            _ => unreachable!(),
        };
        Some((task.key.clone(), work))
    }
}

#[derive(Default)]
struct Shared {
    previews: super::PreviewLoader,
    state: Mutex<State>,
    changed: Condvar,
    #[cfg(test)]
    observe: Option<Observer>,
}

impl Shared {
    fn close(&self) {
        let tasks = {
            let mut state = self.state.lock().unwrap();
            state.closed = true;
            std::mem::take(&mut state.tasks)
        };
        self.changed.notify_all();
        // Closing senders wakes waiters independently of any running native call.
        drop(tasks);
    }

    fn next(&self) -> Option<(Arc<CaptureKey>, Work)> {
        let mut state = self.state.lock().unwrap();
        while !state.closed {
            if let Some(selected) = state.select() {
                return Some(selected);
            }
            state = self.changed.wait(state).unwrap();
        }
        None
    }

    fn run(&self) {
        while let Some((key, work)) = self.next() {
            let result = match work {
                Work::Identify => match Decode::new(key.path()) {
                    Ok(decode) => {
                        let mut state = self.state.lock().unwrap();
                        let Some(i) = state.tasks.iter().position(|t| Arc::ptr_eq(&t.key, &key))
                        else {
                            return; // closed
                        };
                        if state.tasks[i].consumers.is_empty() {
                            state.tasks.remove(i);
                        } else {
                            state.tasks[i].stage = Stage::Ready(decode);
                        }
                        self.changed.notify_all();
                        continue;
                    }
                    Err(error) => Err(error.into()),
                },
                Work::Decode(decode, share) => self.decode(&key, decode, share),
            };
            let task = {
                let mut state = self.state.lock().unwrap();
                let Some(i) = state.tasks.iter().position(|t| Arc::ptr_eq(&t.key, &key)) else {
                    return; // closed
                };
                if let Ok(loaded) = &result {
                    state.live.retain(|(_, lease)| lease.strong_count() > 0);
                    state.live.push((key, Arc::downgrade(loaded)));
                }
                state.tasks.remove(i)
            };
            self.changed.notify_all();
            for consumer in task.consumers {
                let _ = consumer.send.send(result.clone());
            }
        }
    }

    fn decode(&self, key: &CaptureKey, decode: Decode, share: usize) -> Completion {
        #[cfg(test)]
        if let Some(observe) = &self.observe {
            observe(key.path(), share)?;
        }
        let capture = decode
            .run(share)
            .map_err(|error| Error::Acquisition(format!("{}: {error}", key.path().display())))?;
        let loaded = LoadedCapture::new(key.file().clone(), capture)?;
        if !key.matches(&loaded) {
            return Err(Error::Acquisition(
                "decoded RAW differs from its inspected header".into(),
            ));
        }
        Ok(loaded)
    }
}

/// Dropping the last loader or unwinding a worker closes the queue.
struct Owner(Arc<Shared>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[derive(Clone)]
pub struct CaptureLoader {
    owner: Arc<Owner>,
    #[cfg(test)]
    workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
}

struct Demand {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for Demand {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        for index in 0..state.tasks.len() {
            let task = &mut state.tasks[index];
            if let Some(i) = task.consumers.iter().position(|c| c.id == self.id) {
                let retired = task.consumers.swap_remove(i);
                // An in-flight native operation retains its inputs until safe return;
                // a new waiter can still join it. Pending work needs no cleanup.
                if task.consumers.is_empty()
                    && matches!(task.stage, Stage::Queued | Stage::Ready(_))
                {
                    state.tasks.remove(index);
                }
                drop(state);
                self.shared.changed.notify_all();
                drop(retired);
                return;
            }
        }
    }
}

impl Default for CaptureLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureProvider for CaptureLoader {
    fn load_preview(&self, key: CaptureKey) -> super::PreviewFuture<'_> {
        Box::pin(async move { super::provider::preview(&self.owner.0.previews, key).await })
    }

    fn load_capture(&self, key: CaptureKey, priority: Priority) -> super::CaptureFuture<'_> {
        Box::pin(async move {
            let shared = self.owner.0.clone();
            let (send, receive) = oneshot::channel();
            let id = {
                let mut state = shared.state.lock().unwrap();
                if state.closed {
                    return Err(Error::Unavailable("RAW capture worker stopped"));
                }
                state.live.retain(|(_, loaded)| loaded.strong_count() > 0);
                if let Some(loaded) = state
                    .live
                    .iter()
                    .find(|(known, _)| **known == key)
                    .and_then(|(_, loaded)| loaded.upgrade())
                {
                    return Ok(loaded);
                }
                state.next += 1;
                let id = state.next;
                let consumer = Consumer { id, priority, send };
                if let Some(task) = state.tasks.iter_mut().find(|task| *task.key == key) {
                    task.consumers.push(consumer);
                } else {
                    state.tasks.push(Task {
                        key: Arc::new(key),
                        stage: Stage::Queued,
                        consumers: vec![consumer],
                    });
                }
                id
            };
            shared.changed.notify_all();
            let _demand = Demand { shared, id };
            receive
                .await
                .map_err(|_| Error::Unavailable("RAW capture worker stopped"))?
        })
    }
}

impl CaptureLoader {
    pub fn new() -> Self {
        Self::start(2, Shared::default())
    }

    fn start(count: usize, shared: Shared) -> Self {
        let shared = Arc::new(shared);
        let workers = (0..count)
            .map(|_| {
                let worker = shared.clone();
                std::thread::spawn(move || {
                    let owner = Owner(worker);
                    owner.0.run();
                })
            })
            .collect::<Vec<_>>();
        #[cfg(not(test))]
        drop(workers);
        Self {
            owner: Arc::new(Owner(shared)),
            #[cfg(test)]
            workers: Arc::new(Mutex::new(workers)),
        }
    }

    pub fn close(&self) {
        self.owner.0.close();
    }
}

#[cfg(test)]
type Observer = Arc<dyn Fn(&std::path::Path, usize) -> Result<(), Error> + Send + Sync>;

#[cfg(test)]
impl CaptureLoader {
    pub(crate) fn new_observed(
        observe: impl Fn(&std::path::Path, usize) -> Result<(), Error> + Send + Sync + 'static,
    ) -> Self {
        Self::start(
            2,
            Shared {
                observe: Some(Arc::new(observe)),
                ..Default::default()
            },
        )
    }

    pub(crate) fn waiter_count(&self) -> usize {
        self.owner
            .0
            .state
            .lock()
            .unwrap()
            .tasks
            .iter()
            .map(|t| t.consumers.len())
            .sum()
    }

    pub(crate) fn close_and_wait(&self) -> Result<(), String> {
        self.close();
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        for worker in workers {
            worker
                .join()
                .map_err(|_| "capture worker panicked".to_owned())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
