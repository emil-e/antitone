//! Shared preparation and immutable flat-field GPU inputs.
use super::GpuFlatField;
use crate::{Error, flat_field::FlatFieldSettings};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::sync::{Arc, Mutex, Weak};

/// Device-local reuse; active corrections and authored bindings own their own leases.
pub(crate) struct Cache {
    device: wgpu::Device,
    fields: Mutex<Vec<Weak<GpuFlatField>>>,
}

impl Cache {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            device: device.clone(),
            fields: Mutex::default(),
        }
    }

    pub(crate) fn gpu(
        &self,
        map: Option<&Arc<crate::flat_field::FlatField>>,
    ) -> Result<Option<Arc<GpuFlatField>>, Error> {
        let Some(map) = map else { return Ok(None) };
        let mut entries = self.fields.lock().unwrap();
        entries.retain(|entry| entry.strong_count() != 0);
        if let Some(field) = entries
            .iter()
            .filter_map(Weak::upgrade)
            .find(|field| Arc::ptr_eq(field.field(), map) || field.field() == map)
        {
            return Ok(Some(field));
        }
        let field = Arc::new(GpuFlatField::new(&self.device, map.clone())?);
        entries.push(Arc::downgrade(&field));
        Ok(Some(field))
    }
}

type PreparedCorrection = Result<Option<Arc<Correction>>, String>;

#[derive(Clone)]
enum Preparation {
    Ready(PreparedCorrection),
    Pending(Shared<BoxFuture<'static, PreparedCorrection>>),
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

impl From<Option<Arc<Correction>>> for Resources {
    fn from(correction: Option<Arc<Correction>>) -> Self {
        Self {
            map: correction.as_ref().map(|value| value.gpu.field().clone()),
            preparation: Preparation::Ready(Ok(correction)),
        }
    }
}

impl Resources {
    pub fn prepare(settings: Option<FlatFieldSettings>, device: Option<wgpu::Device>) -> Self {
        Self::for_map(
            settings.map(|settings| settings.map),
            device.map(|device| Arc::new(Cache::new(&device))),
        )
    }

    pub(crate) fn for_map(
        map: Option<Arc<crate::flat_field::FlatField>>,
        cache: Option<Arc<Cache>>,
    ) -> Self {
        let Some(map) = map else {
            return Self::default();
        };
        Self {
            map: Some(map.clone()),
            preparation: Preparation::Pending(
                async move {
                    let cache =
                        cache.ok_or_else(|| "Correction resources unavailable".to_owned())?;
                    crate::background::run(move |_| {
                        cache
                            .gpu(Some(&map))
                            .map(|field| field.map(|gpu| Arc::new(Correction { gpu })))
                    })
                    .await
                    .map_err(|_| "Correction preparation worker panicked".to_owned())?
                    .map_err(|error| error.to_string())
                }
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

    pub fn prepared(&self) -> Option<&Arc<Correction>> {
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
            Some(Ok(correction)) => Ok(correction.as_ref().map(|value| value.gpu.clone())),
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
            Preparation::Pending(preparation) => preparation.await,
        }
    }
}

pub struct Correction {
    pub gpu: Arc<GpuFlatField>,
}

impl Correction {
    pub fn prepare(
        device: &wgpu::Device,
        settings: Option<&FlatFieldSettings>,
        previous: Option<&Arc<Self>>,
    ) -> Result<Option<Arc<Self>>, Error> {
        let Some(settings) = settings else {
            return Ok(None);
        };
        if let Some(previous) = previous.filter(|previous| previous.gpu.field() == &settings.map) {
            return Ok(Some(previous.clone()));
        }
        Ok(Some(Arc::new(Self {
            gpu: Arc::new(GpuFlatField::new(device, settings.map.clone())?),
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let settings = FlatFieldSettings::new("reference.dng", map.clone());
        let (started, observed) = futures_channel::oneshot::channel();
        let (release, resume) = futures_channel::oneshot::channel();
        let resources = Resources::prepare(Some(settings), Some(device)).after(async move {
            started.send(()).unwrap();
            resume.await.expect("release correction preparation");
        });

        pollster::block_on(async {
            let mut retired = Box::pin(resources.clone().acquire());
            assert!(
                futures_lite::future::poll_once(&mut retired)
                    .await
                    .is_none()
            );
            observed.await.unwrap();
            let mut kept = Box::pin(resources.clone().acquire());
            assert!(futures_lite::future::poll_once(&mut kept).await.is_none());
            drop(retired);
            assert!(resources.pending());

            release.send(()).unwrap();
            let completed = kept.await.unwrap().expect("prepared correction");
            assert!(Arc::ptr_eq(completed.gpu.field(), &map));
            assert!(Arc::ptr_eq(&completed, resources.prepared().unwrap()));
        });
    }
}
