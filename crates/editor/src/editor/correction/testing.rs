use crate::cancellation::Cancellation;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// Hold an editor consumer at its correction await without starting the lazy GPU preparation.
/// Releasing the gate leaves the real shared resource to prepare and publish its result.
#[derive(Clone, Default)]
pub(in crate::editor) struct Hold {
    entered: Arc<AtomicUsize>,
    released: Cancellation,
}

impl Hold {
    pub fn entered(&self) -> usize {
        self.entered.load(Ordering::Acquire)
    }

    pub fn release(&self) {
        self.released.cancel();
    }

    pub async fn wait(self) {
        self.entered.fetch_add(1, Ordering::Release);
        self.released.wait().await;
    }
}
