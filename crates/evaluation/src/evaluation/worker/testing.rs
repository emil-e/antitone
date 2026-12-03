use futures_channel::oneshot;
use futures_util::future::{FutureExt, Shared};
use std::{cell::RefCell, marker::PhantomData, rc::Rc};

type Admission = Shared<oneshot::Receiver<()>>;

thread_local! {
    static ADMISSION: RefCell<Option<Admission>> = const { RefCell::new(None) };
}

/// Hold dispatch from this test thread without blocking the waiter or other tests.
pub(in crate::evaluation) fn pause() -> Paused {
    let (release, admission) = oneshot::channel();
    ADMISSION.with_borrow_mut(|current| {
        assert!(current.is_none(), "evaluation dispatch is already paused");
        *current = Some(admission.shared());
    });
    Paused(Some(release), PhantomData)
}

pub(in crate::evaluation) struct Paused(Option<oneshot::Sender<()>>, PhantomData<Rc<()>>);

impl Drop for Paused {
    fn drop(&mut self) {
        ADMISSION.with_borrow_mut(Option::take);
        let _ = self.0.take().unwrap().send(());
    }
}

pub(super) async fn wait() {
    let admission = ADMISSION.with_borrow(Clone::clone);
    if let Some(admission) = admission {
        let _ = admission.await;
    }
}
