use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

thread_local! {
    static PAUSE: RefCell<Option<Arc<Pause>>> = const { RefCell::new(None) };
}

pub(super) struct Pause {
    released: AtomicBool,
    changed: event_listener::Event,
}

impl Pause {
    pub(super) async fn wait(&self) {
        let changed = self.changed.listen();
        if !self.released.load(Ordering::Acquire) {
            changed.await;
        }
    }
}

pub(super) fn current() -> Option<Arc<Pause>> {
    PAUSE.with(|slot| slot.borrow().clone())
}

pub(crate) struct PausedWork(Arc<Pause>, PhantomData<Rc<()>>);

/// Defer dispatch from this test thread. Release wakes all queued jobs concurrently.
pub(crate) fn pause() -> PausedWork {
    let pause = Arc::new(Pause {
        released: AtomicBool::new(false),
        changed: event_listener::Event::new(),
    });
    PAUSE.with(|slot| {
        assert!(
            slot.borrow().is_none(),
            "background work is already paused in this test"
        );
        *slot.borrow_mut() = Some(pause.clone());
    });
    PausedWork(pause, PhantomData)
}

impl Drop for PausedWork {
    fn drop(&mut self) {
        PAUSE.with(|slot| *slot.borrow_mut() = None);
        self.0.released.store(true, Ordering::Release);
        self.0.changed.notify(usize::MAX);
    }
}
