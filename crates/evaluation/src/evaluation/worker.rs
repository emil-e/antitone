//! Dispatch synchronous evaluation without transferring its cancellation policy to the caller.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(super) struct Stop {
    requested: AtomicBool,
}

impl Stop {
    pub(super) fn is_cancelled(&self) -> bool {
        self.requested.load(Ordering::Relaxed)
    }
}

struct Retire(Arc<Stop>);

impl Drop for Retire {
    fn drop(&mut self) {
        self.0.requested.store(true, Ordering::Relaxed);
    }
}

/// The waiting future owns cancellation; the worker owns its inputs until it returns.
/// Progress wakes the current waiter without transferring thread or GPU ownership.
pub(super) async fn run<T: Send + 'static>(
    job: impl FnOnce(&Stop, &(dyn Fn() + Sync)) -> T + Send + 'static,
) -> std::thread::Result<T> {
    let stop = Arc::new(Stop::default());
    let _retire = Retire(stop.clone());
    #[cfg(test)]
    testing::wait().await;

    let progress = Arc::new(futures_util::task::AtomicWaker::new());
    let wake = progress.clone();
    let mut dispatched = Box::pin(blocking::unblock(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&stop, &|| wake.wake())))
    }));
    std::future::poll_fn(|cx| {
        progress.register(cx.waker());
        std::future::Future::poll(dispatched.as_mut(), cx)
    })
    .await
}

#[cfg(test)]
pub(super) mod testing;

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::{block_on, poll_once};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn retiring_a_running_wait_signals_only_its_worker_and_preserves_owned_inputs() {
        block_on(async {
            let input = Arc::new([2, 4, 6]);
            let lease = Arc::downgrade(&input);
            let (entered, started) = mpsc::channel();
            let (release, resume) = mpsc::channel();
            let (finished, cleaned) = mpsc::channel();
            let mut work = Box::pin(run(move |stop, _| {
                entered.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(5)).unwrap();
                let settled = (stop.is_cancelled(), input[1]);
                drop(input);
                finished.send(settled).unwrap();
            }));
            assert!(poll_once(&mut work).await.is_none());
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(work);
            assert!(lease.upgrade().is_some());
            release.send(()).unwrap();
            assert_eq!(
                cleaned.recv_timeout(Duration::from_secs(5)).unwrap(),
                (true, 4)
            );
            assert!(lease.upgrade().is_none());
            assert!(!run(|stop, _| stop.is_cancelled()).await.unwrap());
        });
    }

    #[test]
    fn progress_wakes_the_current_waiter_before_completion() {
        use futures_util::task::{ArcWake, waker_ref};
        use std::{future::Future, sync::atomic::AtomicUsize, task::Context};

        #[derive(Default)]
        struct Wakes(AtomicUsize);
        impl ArcWake for Wakes {
            fn wake_by_ref(arc: &Arc<Self>) {
                arc.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let (advance, advance_worker) = mpsc::channel();
        let (progressed, worker_progress) = mpsc::channel();
        let (finish, finish_worker) = mpsc::channel();
        let deadline = Duration::from_secs(5);
        let mut work = Box::pin(run(move |_, progress| {
            advance_worker.recv_timeout(deadline).unwrap();
            progress();
            progressed.send(()).unwrap();
            finish_worker.recv_timeout(deadline).unwrap();
        }));
        let retired = Arc::new(Wakes::default());
        let current = Arc::new(Wakes::default());
        for waiter in [&retired, &current] {
            assert!(
                work.as_mut()
                    .poll(&mut Context::from_waker(&waker_ref(waiter)))
                    .is_pending()
            );
        }
        let counts = || [&retired, &current].map(|w| w.0.load(Ordering::SeqCst));
        let [old, new] = counts();
        advance.send(()).unwrap();
        worker_progress.recv_timeout(deadline).unwrap();
        assert_eq!(counts(), [old, new + 1]);
        finish.send(()).unwrap();
        block_on(work).unwrap();
    }

    #[test]
    fn worker_panics_are_returned_to_the_waiter() {
        assert!(block_on(run(|_, _| panic!("failed evaluation"))).is_err());
    }
}
