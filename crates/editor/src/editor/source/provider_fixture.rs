use crate::{
    capture::{CaptureFuture, CaptureKey, CaptureProvider, Error, PreviewFuture, Priority},
    scan::LoadedCapture,
};
use futures_channel::oneshot;
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

// Holding a request withholds delivery at the provider boundary. Even after
// successful acquisition, it does not identify a native call or its phases.
pub(crate) struct ProviderFixture {
    backend: Arc<dyn CaptureProvider>,
    milestone: Milestone,
    on_load: Box<OnLoad>,
}

#[derive(Clone, Copy)]
enum Milestone {
    Admission,
    Acquired,
}

type CaptureResult = Result<Arc<LoadedCapture>, Error>;
type Delivery = Option<CaptureResult>;
type OnLoad = dyn Fn(&CaptureKey, Priority, Option<&Arc<LoadedCapture>>) -> Option<oneshot::Receiver<Delivery>>
    + Send
    + Sync;

impl ProviderFixture {
    pub(crate) fn observing(
        backend: Arc<dyn CaptureProvider>,
        observe: impl Fn(&CaptureKey, Priority) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend,
            milestone: Milestone::Admission,
            on_load: Box::new(move |key, priority, _| {
                observe(key, priority);
                None
            }),
        })
    }

    pub(crate) fn holding(
        backend: Arc<dyn CaptureProvider>,
        matches: impl Fn(&CaptureKey, Priority) -> bool + Send + Sync + 'static,
    ) -> (Arc<Self>, HeldCaptures) {
        Self::with_held_captures(backend, Milestone::Admission, matches)
    }

    /// Hold delivery of a successful production acquisition until the test replies.
    pub(crate) fn holding_after_acquisition(
        backend: Arc<dyn CaptureProvider>,
        matches: impl Fn(&CaptureKey, Priority) -> bool + Send + Sync + 'static,
    ) -> (Arc<Self>, HeldCaptures) {
        Self::with_held_captures(backend, Milestone::Acquired, matches)
    }

    fn with_held_captures(
        backend: Arc<dyn CaptureProvider>,
        milestone: Milestone,
        matches: impl Fn(&CaptureKey, Priority) -> bool + Send + Sync + 'static,
    ) -> (Arc<Self>, HeldCaptures) {
        let (entered, requests) = mpsc::channel();
        let enabled = Arc::new(AtomicBool::new(true));
        let holding = enabled.clone();
        let fixture = Self {
            backend,
            milestone,
            on_load: Box::new(move |key, priority, acquired| {
                if !holding.load(Ordering::Acquire) || !matches(key, priority) {
                    return None;
                }
                let (reply, result) = oneshot::channel();
                entered
                    .send(HeldCapture {
                        key: key.clone(),
                        acquired: acquired.map(Arc::downgrade),
                        priority,
                        reply,
                    })
                    .unwrap_or_else(|_| panic!("source fixture controller dropped while holding"));
                Some(result)
            }),
        };
        (Arc::new(fixture), HeldCaptures { enabled, requests })
    }
}

impl CaptureProvider for ProviderFixture {
    fn load_capture(&self, key: CaptureKey, priority: Priority) -> CaptureFuture<'_> {
        Box::pin(async move {
            let acquired = match self.milestone {
                Milestone::Admission => None,
                Milestone::Acquired => {
                    Some(self.backend.load_capture(key.clone(), priority).await?)
                }
            };
            if let Some(result) = (self.on_load)(&key, priority, acquired.as_ref())
                && let Some(delivered) = result
                    .await
                    .map_err(|_| Error::Unavailable("held source reply dropped"))?
            {
                return delivered;
            }
            match acquired {
                Some(source) => Ok(source),
                None => self.backend.load_capture(key, priority).await,
            }
        })
    }

    fn load_preview(&self, key: CaptureKey) -> PreviewFuture<'_> {
        self.backend.load_preview(key)
    }
}

pub(crate) struct HeldCaptures {
    enabled: Arc<AtomicBool>,
    requests: mpsc::Receiver<HeldCapture>,
}

impl HeldCaptures {
    pub(crate) fn take(&self) -> Option<HeldCapture> {
        match self.requests.try_recv() {
            Ok(source) => Some(source),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => panic!("source fixture provider dropped"),
        }
    }

    #[track_caller]
    pub(crate) fn wait_in<T>(
        &self,
        app: &mut crate::application::test_support::TestApplication<'_, T>,
        timeout: Duration,
    ) -> HeldCapture {
        let admitted = std::cell::Cell::new(None);
        app.run_until(timeout, |_| {
            let request = self.take();
            let found = request.is_some();
            admitted.set(request);
            found
        });
        admitted.into_inner().expect("observed source request")
    }

    #[track_caller]
    pub(crate) fn wait(&self, timeout: Duration) -> HeldCapture {
        self.requests
            .recv_timeout(timeout)
            .expect("source request was not admitted")
    }

    // Only future admissions change: each already held request still owns a reply.
    pub(crate) fn allow_future(&self) {
        self.enabled.store(false, Ordering::Release);
    }
}

pub(crate) struct HeldCapture {
    pub(crate) key: CaptureKey,
    pub(crate) acquired: Option<Weak<LoadedCapture>>,
    pub(crate) priority: Priority,
    reply: oneshot::Sender<Delivery>,
}

impl HeldCapture {
    pub(crate) fn is_retired(&self) -> bool {
        self.reply.is_canceled()
    }

    /// Deliver the backend result, acquiring it now if held at admission.
    pub(crate) fn resume(self) -> bool {
        self.reply.send(None).is_ok()
    }

    /// Deliver a result independently of a native request. False means the consumer retired.
    pub(crate) fn complete(self, result: CaptureResult) -> bool {
        self.reply.send(Some(result)).is_ok()
    }
}
