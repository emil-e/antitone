//! Test fixture for editor-owned dispatch; the actual job runs in the core blocking pool.
use crate::{Error, cancellation::Cancellation};

#[path = "../../../tests/support/background_pause.rs"]
pub(crate) mod testing;

pub(crate) async fn await_dispatch() {
    if let Some(pause) = testing::current() {
        pause.wait().await;
    }
}

pub(crate) async fn run<T, F>(job: F) -> std::thread::Result<T>
where
    T: Send + 'static,
    F: FnOnce(Cancellation) -> T + Send + 'static,
{
    await_dispatch().await;
    antitone::background::run(job).await
}

pub(crate) async fn compute<T: Send + 'static>(
    cancelled: &Cancellation,
    job: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<Option<T>, Error> {
    await_dispatch().await;
    antitone::background::compute(cancelled, job).await
}
