//! A catalogue selection identifies work before a numeric LUT exists. Only graph
//! authors own the wait; cancelling the last one releases the blocking job.
use super::{Looks, Lut};
use crate::{
    Error,
    colour_treatments::{authoring::DEFAULT_GRID, cache::Cache, reproduction::Selection},
};
use futures_util::future::{BoxFuture, FutureExt, WeakShared};
use std::sync::{Arc, Weak};

type Bake = BoxFuture<'static, Result<Arc<Lut>, Error>>;

enum Entry {
    Baking(WeakShared<Bake>),
    Ready(Weak<Lut>),
    Failed(Error),
}

#[derive(Default)]
pub(super) struct Reproductions {
    entries: Vec<(Selection, Entry)>,
}

impl Looks {
    pub(crate) fn cached_reproduction(
        &self,
        selection: Selection,
    ) -> Option<Result<Arc<Lut>, Error>> {
        let cache = self.reproductions.lock().unwrap();
        let (_, entry) = cache.entries.iter().find(|(key, _)| *key == selection)?;
        match entry {
            Entry::Ready(lut) => lut.upgrade().map(Ok),
            Entry::Failed(error) => Some(Err(error.clone())),
            Entry::Baking(_) => None,
        }
    }

    pub(crate) async fn reproduction(&self, selection: Selection) -> Result<Arc<Lut>, Error> {
        let flight = {
            let mut cache = self.reproductions.lock().unwrap();
            cache.entries.retain(|(_, entry)| match entry {
                Entry::Baking(work) => work.upgrade().is_some(),
                Entry::Ready(lut) => lut.strong_count() > 0,
                Entry::Failed(_) => true,
            });
            let existing = cache.entries.iter().find(|(key, _)| *key == selection);
            let work = match existing.map(|(_, entry)| entry) {
                Some(Entry::Ready(lut)) => {
                    if let Some(lut) = lut.upgrade() {
                        self.remember(&lut);
                        return Ok(lut);
                    }
                    None
                }
                Some(Entry::Failed(error)) => return Err(error.clone()),
                Some(Entry::Baking(work)) => work.upgrade(),
                None => None,
            };
            work.unwrap_or_else(|| {
                let work = self.bake(selection).shared();
                cache.entries.retain(|(key, _)| *key != selection);
                cache
                    .entries
                    .push((selection, Entry::Baking(work.downgrade().unwrap())));
                work
            })
        };
        // A first poll can be speculative. Defer driving even an existing bake
        // until this caller commits to waiting for it.
        futures_lite::future::yield_now().await;
        // Keep the shared result joinable until it is visible in the cache.
        let result = flight.clone().await;
        let mut cache = self.reproductions.lock().unwrap();
        let Some(index) = cache
            .entries
            .iter()
            .position(|(key, entry)| *key == selection && matches!(entry, Entry::Baking(_)))
        else {
            return result;
        };
        let entry = match &result {
            Ok(lut) => {
                self.remember(lut);
                Entry::Ready(Arc::downgrade(lut))
            }
            Err(error) => Entry::Failed(error.clone()),
        };
        cache.entries[index].1 = entry;
        result
    }

    fn bake(&self, selection: Selection) -> Bake {
        let device = self.device.clone();
        let resources = self.cache.clone();
        async move {
            crate::background::run(move |stop| {
                let asset = match Cache::default_location() {
                    Some(disk) => disk.prepare(selection, DEFAULT_GRID, &stop.flag())?,
                    None => selection.bake(DEFAULT_GRID, &stop.flag())?,
                };
                if stop.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                resources
                    .lock()
                    .unwrap()
                    .get(&device, asset.lut())
                    .map(|(lut, _)| lut)
            })
            .await
            .map_err(|_| Error::Rendering("Reproduction worker panicked".into()))?
        }
        .boxed()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn two_recent_numeric_uploads_survive_between_requests_but_not_pressure() {
        let (device, _queue) = crate::gpu::test_device();
        let looks = Looks::new(&device);
        let acquire = |v| {
            looks
                .resource(
                    &crate::colour_treatments::Lut3D::new(2, [0.; 3], [1.; 3], vec![[v; 3]; 8])
                        .unwrap(),
                )
                .unwrap()
        };
        let first = Arc::downgrade(&acquire(0.1));
        let second = Arc::downgrade(&acquire(0.2));
        assert!(first.ptr_eq(&Arc::downgrade(&acquire(0.1))));
        assert_eq!(looks.uploads(), 2);
        let live = acquire(0.3);
        assert!(second.upgrade().is_none());
        assert!(first.upgrade().is_some());
        looks.set_retention(false);
        assert!(first.upgrade().is_none());
        assert!(Arc::ptr_eq(&live, &acquire(0.3)));
        drop(live);
        assert_eq!(looks.live_resources(), 0);
        looks.set_retention(true);
        assert_eq!(looks.live_resources(), 0);
        drop(acquire(0.3));
        assert_eq!(looks.live_resources(), 1);
    }

    #[test]
    fn joining_a_cold_bake_does_not_drive_it_on_the_first_poll() {
        let (device, _queue) = crate::gpu::test_device();
        let looks = Looks::new(&device);
        let selection = Selection::BlackAndWhitePrint(
            crate::colour_treatments::monochrome::Paper::default().into(),
        );
        let (started, mut observed) = futures_channel::oneshot::channel();
        let bake: Bake = async move {
            started.send(()).unwrap();
            Err(Error::Cancelled)
        }
        .boxed();
        let shared = bake.shared();
        looks
            .reproductions
            .lock()
            .unwrap()
            .entries
            .push((selection, Entry::Baking(shared.downgrade().unwrap())));
        assert!(looks.reproduction(selection).now_or_never().is_none());
        assert_eq!(observed.try_recv().unwrap(), None);
        assert!(matches!(
            pollster::block_on(looks.reproduction(selection)),
            Err(Error::Cancelled)
        ));
        assert_eq!(observed.try_recv().unwrap(), Some(()));
    }

    #[test]
    fn only_live_calculations_hold_the_cold_bake_and_a_warm_request_does_not_suspend() {
        let (device, _queue) = crate::gpu::test_device();
        let looks = Looks::new(&device);
        let selection = Selection::BlackAndWhitePrint(
            crate::colour_treatments::monochrome::Paper::default().into(),
        );

        let work = || {
            let cache = looks.reproductions.lock().unwrap();
            let [(key, Entry::Baking(bake))] = &cache.entries[..] else {
                panic!("expected one shared bake")
            };
            assert_eq!(*key, selection);
            bake.upgrade()
        };

        let pause = crate::background::testing::pause();
        let mut first = Box::pin(looks.reproduction(selection));
        assert!(looks.reproductions.lock().unwrap().entries.is_empty());
        assert!(first.as_mut().now_or_never().is_none());
        let mut second = Box::pin(looks.reproduction(selection));
        let bake = work().unwrap();
        assert!(second.as_mut().now_or_never().is_none());
        assert!(work().unwrap().ptr_eq(&bake));
        drop(bake);
        drop(first);
        assert!(work().is_some());
        drop(second);
        assert!(
            work().is_none(),
            "a withdrawn request must not pin the worker"
        );

        let mut next = Box::pin(looks.reproduction(selection));
        assert!(next.as_mut().now_or_never().is_none());
        drop(pause);
        let lut = pollster::block_on(next).unwrap();
        let lease = Arc::downgrade(&lut);
        drop(lut);
        let warm = looks
            .reproduction(selection)
            .now_or_never()
            .unwrap()
            .unwrap();
        assert!(lease.ptr_eq(&Arc::downgrade(&warm)));
        looks.set_retention(false);
        assert!(Arc::ptr_eq(
            &warm,
            &looks
                .reproduction(selection)
                .now_or_never()
                .unwrap()
                .unwrap()
        ));
        drop(warm);
        assert!(lease.upgrade().is_none());
        assert!(looks.cached_reproduction(selection).is_none());
    }
}
