use crate::{
    Error,
    scan::{CameraPixels, DevelopedSource},
    source::{PreviewFuture, Priority, SourceFuture, SourceKey, SourceProvider},
};
use futures_channel::oneshot;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

// Holding a request withholds delivery at the provider boundary. Even after
// successful acquisition, it does not identify a native call or its phases.
pub(crate) struct ProviderFixture {
    backend: Arc<dyn SourceProvider>,
    milestone: Milestone,
    on_load: Box<OnLoad>,
}

#[derive(Clone, Copy)]
enum Milestone {
    Admission,
    Acquired,
}

type SourceResult = Result<Arc<DevelopedSource>, Error>;
type Delivery = Option<SourceResult>;
type OnLoad = dyn Fn(&SourceKey, Priority) -> Option<oneshot::Receiver<Delivery>> + Send + Sync;

impl ProviderFixture {
    pub(crate) fn observing(
        backend: Arc<dyn SourceProvider>,
        observe: impl Fn(&SourceKey, Priority) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend,
            milestone: Milestone::Admission,
            on_load: Box::new(move |key, priority| {
                observe(key, priority);
                None
            }),
        })
    }

    pub(crate) fn holding(
        backend: Arc<dyn SourceProvider>,
        matches: impl Fn(&SourceKey, Priority) -> bool + Send + Sync + 'static,
    ) -> (Arc<Self>, HeldSources) {
        Self::with_held_sources(backend, Milestone::Admission, matches)
    }

    /// Hold delivery of a successful production acquisition until the test replies.
    pub(crate) fn holding_after_acquisition(
        backend: Arc<dyn SourceProvider>,
        matches: impl Fn(&SourceKey, Priority) -> bool + Send + Sync + 'static,
    ) -> (Arc<Self>, HeldSources) {
        Self::with_held_sources(backend, Milestone::Acquired, matches)
    }

    fn with_held_sources(
        backend: Arc<dyn SourceProvider>,
        milestone: Milestone,
        matches: impl Fn(&SourceKey, Priority) -> bool + Send + Sync + 'static,
    ) -> (Arc<Self>, HeldSources) {
        let (entered, requests) = mpsc::channel();
        let enabled = Arc::new(AtomicBool::new(true));
        let holding = enabled.clone();
        let fixture = Self {
            backend,
            milestone,
            on_load: Box::new(move |key, priority| {
                if !holding.load(Ordering::Acquire) || !matches(key, priority) {
                    return None;
                }
                let (reply, result) = oneshot::channel();
                entered
                    .send(HeldSource {
                        key: key.clone(),
                        priority,
                        reply,
                    })
                    .unwrap_or_else(|_| panic!("source fixture controller dropped while holding"));
                Some(result)
            }),
        };
        (Arc::new(fixture), HeldSources { enabled, requests })
    }
}

impl SourceProvider for ProviderFixture {
    fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_> {
        Box::pin(async move {
            let acquired = match self.milestone {
                Milestone::Admission => None,
                Milestone::Acquired => Some(self.backend.load_source(key.clone(), priority).await?),
            };
            if let Some(result) = (self.on_load)(&key, priority)
                && let Some(delivered) = result
                    .await
                    .map_err(|_| Error::UnusableSample("held source reply dropped"))?
            {
                return delivered;
            }
            match acquired {
                Some(source) => Ok(source),
                None => self.backend.load_source(key, priority).await,
            }
        })
    }

    fn available_proxy(&self, key: &SourceKey) -> Option<Arc<CameraPixels>> {
        self.backend.available_proxy(key)
    }

    fn load_preview(&self, key: SourceKey) -> PreviewFuture<'_> {
        self.backend.load_preview(key)
    }
}

pub(crate) struct HeldSources {
    enabled: Arc<AtomicBool>,
    requests: mpsc::Receiver<HeldSource>,
}

impl HeldSources {
    pub(crate) fn take(&self) -> Option<HeldSource> {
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
    ) -> HeldSource {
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
    pub(crate) fn wait(&self, timeout: Duration) -> HeldSource {
        self.requests
            .recv_timeout(timeout)
            .expect("source request was not admitted")
    }

    // Only future admissions change: each already held request still owns a reply.
    pub(crate) fn allow_future(&self) {
        self.enabled.store(false, Ordering::Release);
    }
}

pub(crate) struct HeldSource {
    pub(crate) key: SourceKey,
    pub(crate) priority: Priority,
    reply: oneshot::Sender<Delivery>,
}

impl HeldSource {
    pub(crate) fn is_retired(&self) -> bool {
        self.reply.is_canceled()
    }

    /// Deliver the backend result, acquiring it now if held at admission.
    pub(crate) fn resume(self) -> bool {
        self.reply.send(None).is_ok()
    }

    /// Deliver a result independently of a native request. False means the consumer retired.
    pub(crate) fn complete(self, result: SourceResult) -> bool {
        self.reply.send(Some(result)).is_ok()
    }
}
