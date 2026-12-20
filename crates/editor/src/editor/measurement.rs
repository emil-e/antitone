use super::*;
use crate::cancellation::Cancellation;
use std::future::Future;

pub(super) mod query;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod tests;

pub(super) fn query_gpu(capture: Option<&GpuHandles>) -> Result<&GpuHandles, Error> {
    capture.ok_or_else(|| Error::Gpu("image-query services unavailable".into()))
}

/// Await photographic work with cancellable measurement feedback, independently of selection.
pub(super) async fn run<T>(
    cx: &context::Context<'_>,
    label: &str,
    work: impl Future<Output = Result<T, String>>,
) -> Option<T> {
    let activity = cx.activity(
        ActivityOptions::new(format!("Measuring {label}…"))
            .modal()
            .cancellable(
                "Cancel measurement",
                "Cancelling measurement…",
                Cancellation::default(),
            ),
    )?;
    let stopped = async {
        activity.cancelled().await;
        None
    };
    let result = futures_lite::future::or(stopped, async { Some(work.await) }).await;
    drop(activity);
    if let Some(Err(error)) = &result {
        cx.status(error);
    }
    result.and_then(Result::ok)
}

/// Execute the captured synchronous measurement off the UI thread.
pub(super) async fn query<T: Send + 'static>(
    #[cfg(test)] gate: Option<testing::Gate>,
    work: impl FnOnce(Cancellation) -> Result<T, Error> + Send + 'static,
) -> Result<T, String> {
    crate::background::run(move |cancelled| {
        #[cfg(test)]
        if let Some(gate) = &gate
            && !gate.is_after_work()
        {
            gate.wait(cancelled.clone())?;
        }
        let result = work(cancelled.clone()).map_err(|error| error.to_string());
        #[cfg(test)]
        if let Some(gate) = &gate
            && gate.is_after_work()
        {
            gate.wait(cancelled)?;
        }
        result
    })
    .await
    .map_err(|_| "Measurement worker panicked".to_owned())?
}

#[cfg(test)]
impl Editor {
    pub(super) fn measurement_pending(&self) -> bool {
        self.activities.any(|view| {
            view.title.starts_with("Measuring ") || view.title == "Cancelling measurement…"
        })
    }
}
