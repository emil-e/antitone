//! Shared preparation and immutable flat-field GPU inputs.
use super::GpuFlatField;
use crate::{Error, flat_field::FlatField};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};
use std::sync::{Arc, Mutex, Weak};

/// Device-local reuse; active corrections and authored bindings own their own leases.
pub struct Cache {
    device: wgpu::Device,
    fields: Mutex<Vec<Weak<GpuFlatField>>>,
    preparations: Mutex<Vec<(Weak<FlatField>, WeakShared<Upload>)>>,
}

impl Cache {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            device: device.clone(),
            fields: Mutex::default(),
            preparations: Mutex::default(),
        }
    }

    /// Independent consumers can drive the same upload without retaining idle fields.
    /// Keep this lookup off the lock held during GPU allocation.
    pub fn prepare(self: &Arc<Self>, map: Option<&Arc<FlatField>>) -> Resources {
        let Some(map) = map else {
            return Resources::default();
        };
        let mut jobs = self.preparations.lock().unwrap();
        jobs.retain(|(_, job)| job.upgrade().is_some());
        if let Some(preparation) = jobs.iter().find_map(|(key, job)| {
            let key = key.upgrade()?;
            (Arc::ptr_eq(&key, map) || &key == map)
                .then(|| job.upgrade())
                .flatten()
        }) {
            return Resources {
                map: Some(map.clone()),
                preparation: Preparation::Pending(preparation),
            };
        }
        // A graph can still hold the GPU lease after the last preparation handle drops.
        if let Ok(fields) = self.fields.try_lock()
            && let Some(field) = Self::find(&fields, map)
        {
            return Some(field).into();
        }
        let cache = self.clone();
        let field = map.clone();
        let job = async move {
            crate::background::run(move |_| cache.gpu(Some(&field)))
                .await
                .map_err(|_| "Correction preparation worker panicked".to_owned())?
                .map_err(|error| error.to_string())
        }
        .boxed()
        .shared();
        jobs.push((Arc::downgrade(map), job.downgrade().unwrap()));
        Resources {
            map: Some(map.clone()),
            preparation: Preparation::Pending(job),
        }
    }

    fn find(fields: &[Weak<GpuFlatField>], map: &Arc<FlatField>) -> Option<Arc<GpuFlatField>> {
        fields
            .iter()
            .filter_map(Weak::upgrade)
            .find(|field| Arc::ptr_eq(field.field(), map) || field.field() == map)
    }

    pub(crate) fn gpu(
        &self,
        map: Option<&Arc<FlatField>>,
    ) -> Result<Option<Arc<GpuFlatField>>, Error> {
        let Some(map) = map else { return Ok(None) };
        let mut entries = self.fields.lock().unwrap();
        entries.retain(|entry| entry.strong_count() != 0);
        if let Some(field) = Self::find(&entries, map) {
            return Ok(Some(field));
        }
        let field = Arc::new(GpuFlatField::new(&self.device, map.clone())?);
        entries.push(Arc::downgrade(&field));
        Ok(Some(field))
    }
}

type PreparedCorrection = Result<Option<Arc<GpuFlatField>>, String>;
type Upload = BoxFuture<'static, PreparedCorrection>;

#[derive(Clone)]
enum Preparation {
    Ready(PreparedCorrection),
    Pending(Shared<Upload>),
}

/// The requested map remains known before its shared GPU preparation finishes.
#[derive(Clone)]
pub struct Resources {
    map: Option<Arc<crate::flat_field::FlatField>>,
    preparation: Preparation,
}

impl Default for Resources {
    fn default() -> Self {
        Self {
            map: None,
            preparation: Preparation::Ready(Ok(None)),
        }
    }
}

impl From<Option<Arc<GpuFlatField>>> for Resources {
    fn from(correction: Option<Arc<GpuFlatField>>) -> Self {
        Self {
            map: correction.as_ref().map(|value| value.field().clone()),
            preparation: Preparation::Ready(Ok(correction)),
        }
    }
}

impl Resources {
    pub fn unavailable(map: Arc<FlatField>) -> Self {
        Self {
            map: Some(map),
            preparation: Preparation::Pending(
                async { Err("Correction resources unavailable".to_owned()) }
                    .boxed()
                    .shared(),
            ),
        }
    }

    #[cfg(test)]
    pub(crate) fn after(
        self,
        wait: impl std::future::Future<Output = ()> + Send + 'static,
    ) -> Self {
        Self {
            map: self.map.clone(),
            preparation: Preparation::Pending(
                async move {
                    wait.await;
                    self.acquire().await
                }
                .boxed()
                .shared(),
            ),
        }
    }

    pub fn map(&self) -> Option<&Arc<crate::flat_field::FlatField>> {
        self.map.as_ref()
    }

    fn result(&self) -> Option<&PreparedCorrection> {
        match &self.preparation {
            Preparation::Ready(result) => Some(result),
            Preparation::Pending(preparation) => preparation.peek(),
        }
    }

    pub fn prepared(&self) -> Option<&Arc<GpuFlatField>> {
        self.result()?.as_ref().ok()?.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.result()?.as_ref().err().map(String::as_str)
    }

    pub fn pending(&self) -> bool {
        self.result().is_none()
    }

    pub fn gpu(&self) -> Result<Option<Arc<GpuFlatField>>, Error> {
        match self.result() {
            Some(Ok(correction)) => Ok(correction.clone()),
            Some(Err(error)) => Err(Error::Gpu(error.clone())),
            None => Err(Error::Gpu("Correction resources are preparing".into())),
        }
    }

    /// Drive shared preparation outside paint without exposing the GPU correction.
    pub async fn wait_until_ready(self) -> Result<(), String> {
        self.acquire().await.map(|_| ())
    }

    pub async fn acquire(self) -> PreparedCorrection {
        match self.preparation {
            Preparation::Ready(result) => result,
            Preparation::Pending(preparation) => {
                // Yield per waiter: a speculative first poll must not drive a
                // shared upload, even if another waiter already polled it.
                if preparation.peek().is_none() {
                    futures_lite::future::yield_now().await;
                }
                preparation.await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_requests_join_the_upload_and_reuse_only_live_fields() {
        let (device, _) = crate::gpu::test_device();
        let cache = Arc::new(Cache::new(&device));
        let map = Arc::new(
            FlatField::from_nodes([0, 0, 16, 16], [2, 2], vec![glam::DVec3::ONE; 4]).unwrap(),
        );
        let observer = cache.prepare(Some(&map));
        let field = pollster::block_on(cache.prepare(Some(&map)).acquire())
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&field, observer.prepared().unwrap()));
        assert!(
            observer.clone().acquire().now_or_never().is_some(),
            "a shared completed upload is ready on first poll"
        );
        drop(observer);
        assert!(Arc::ptr_eq(
            &field,
            cache.prepare(Some(&map)).prepared().unwrap()
        ));
        let lease = Arc::downgrade(&field);
        drop(field);
        assert!(lease.upgrade().is_none());
        assert!(cache.prepare(Some(&map)).pending());
    }

    #[test]
    fn retiring_one_polled_correction_wait_does_not_cancel_an_independent_waiter() {
        let (device, _) = crate::gpu::test_device();
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [0, 0, 16, 16],
                [2, 2],
                vec![glam::DVec3::splat(1.25); 4],
            )
            .unwrap(),
        );
        let cache = Arc::new(Cache::new(&device));
        let (started, mut observed) = futures_channel::oneshot::channel();
        let (release, resume) = futures_channel::oneshot::channel();
        let resources = cache.prepare(Some(&map)).after(async move {
            started.send(()).unwrap();
            resume.await.expect("release correction preparation");
        });

        pollster::block_on(async {
            let mut retired = Box::pin(resources.clone().acquire());
            assert!(retired.as_mut().now_or_never().is_none());
            let mut kept = Box::pin(resources.clone().acquire());
            assert!(kept.as_mut().now_or_never().is_none());
            assert_eq!(
                observed.try_recv().unwrap(),
                None,
                "both first polls are speculative"
            );
            assert!(retired.as_mut().now_or_never().is_none());
            assert_eq!(observed.try_recv().unwrap(), Some(()));
            drop(retired);
            assert!(resources.pending());

            release.send(()).unwrap();
            let completed = kept.await.unwrap().expect("prepared correction");
            assert!(Arc::ptr_eq(completed.field(), &map));
            assert!(Arc::ptr_eq(&completed, resources.prepared().unwrap()));
        });
    }
}
