use crate::cancellation::Cancellation;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// Park an accepted export before graph authoring while its cancellation remains live.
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
