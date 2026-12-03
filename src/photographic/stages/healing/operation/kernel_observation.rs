//! Test instrumentation captured with an actual authored healer, before dispatch.

use super::{Arc, CpuKernel, HealingIdentity};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU64, Ordering},
};

type Decorator = Box<dyn Fn(Arc<dyn CpuKernel>) -> Arc<dyn CpuKernel>>;
thread_local! {
    static ACTIVE: RefCell<Option<Decorator>> = const { RefCell::new(None) };
}

pub(crate) fn while_authoring<T>(
    decorator: impl Fn(Arc<dyn CpuKernel>) -> Arc<dyn CpuKernel> + 'static,
    author: impl FnOnce() -> T,
) -> T {
    ACTIVE.with_borrow_mut(|active| {
        assert!(active.is_none(), "healer observation is already active");
        *active = Some(Box::new(decorator));
    });
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.with_borrow_mut(Option::take);
        }
    }
    let _reset = Reset;
    author()
}

pub(super) fn decorate(
    mut identity: HealingIdentity,
    kernel: Arc<dyn CpuKernel>,
) -> (HealingIdentity, Arc<dyn CpuKernel>) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    ACTIVE.with_borrow(|active| match active {
        Some(decorate) => {
            // A previously retained solve must not hide the observed execution.
            identity.observation = Some(NEXT.fetch_add(1, Ordering::Relaxed));
            (identity, decorate(kernel))
        }
        None => (identity, kernel),
    })
}
