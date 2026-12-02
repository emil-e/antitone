use super::*;
use crate::{
    processing::InputSettings,
    source::{SourceFuture, SourceLoader},
};
use futures_lite::future::{block_on, poll_once};
use std::{
    sync::{Mutex, mpsc},
    time::Duration,
};

#[test]
fn cancelling_actual_camera_capture_waits_for_the_running_worker_and_yields_no_samples() {
    struct ObservedCapture {
        backend: SourceLoader,
        observe: Arc<dyn Fn() + Send + Sync>,
    }

    impl SourceProvider for ObservedCapture {
        fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_> {
            self.backend.load_source(key, priority)
        }

        fn camera_capture_observer(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
            Some(self.observe.clone())
        }
    }

    let file = crate::raw::fixture::bayer_dng();
    let input = Input::reference(
        file.path().to_owned(),
        FileKey::new(file.path()),
        Some([1.; 4]),
        InputSettings::default(),
        Arc::default(),
    );
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    let provider = ObservedCapture {
        backend: SourceLoader::new(),
        observe: Arc::new(move || {
            entered.send(()).unwrap();
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }),
    };
    let acquired = block_on(input.source(&provider, Priority::Foreground)).unwrap();
    let original = Arc::downgrade(acquired.developed());
    let cancelled = crate::cancellation::Cancellation::default();
    let mut capture = std::pin::pin!(acquired.camera_samples(&cancelled));
    assert!(block_on(poll_once(&mut capture)).is_none());
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    cancelled.cancel();
    assert!(block_on(poll_once(&mut capture)).is_none());
    assert!(
        original.upgrade().is_some(),
        "the actual capture still owns its source"
    );

    release.send(()).unwrap();
    assert!(block_on(capture).unwrap().is_none());
    assert!(original.upgrade().is_none());
    provider.backend.close_and_wait().unwrap();
}
