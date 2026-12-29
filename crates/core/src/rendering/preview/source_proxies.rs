//! Device-local, ungraded samples. Only consumers own uploads and in-flight work.
use super::PreviewRenderer;
use crate::{
    Error,
    gpu::submission::{DeviceId, Queue},
    photographic::camera::{ProcessingSource, SourceGeometry, identity::Identity},
    source::{
        CapturedSource, Priority, SourceKey, SourceProxies, SourceProxy, source_proxies::Lookup,
    },
};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};
use std::sync::{Arc, Mutex, Weak};

pub(crate) struct GpuProxyLoad {
    pub upload: Shared<Upload>,
    pub capture: Option<Arc<CapturedSource>>,
    pub lookup: Option<Lookup>,
}

pub struct GpuSourceProxy {
    device: DeviceId,
    pub(crate) source: Arc<ProcessingSource>,
    pub(crate) identity: Identity,
}

impl GpuSourceProxy {
    fn upload(
        device: &wgpu::Device,
        queue: &Queue,
        pixels: &SourceProxy,
        area: [u32; 4],
    ) -> Result<Arc<Self>, Error> {
        let size = pixels.dimensions();
        let geometry = SourceGeometry::new(area, size)?;
        let source = ProcessingSource::new_continuous(
            device,
            &pixels.expand(),
            pixels.camera_to_ap1(),
            Some(geometry),
        )?;
        Ok(Arc::new(Self {
            device: queue.device_id(),
            source: Arc::new(source),
            identity: Identity::proxy(pixels),
        }))
    }

    #[cfg(test)]
    pub(super) fn from_source(
        queue: &Queue,
        source: Arc<ProcessingSource>,
        identity: Identity,
    ) -> Self {
        Self {
            device: queue.device_id(),
            source,
            identity,
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(
        device: &wgpu::Device,
        queue: &Queue,
        pixels: &SourceProxy,
        area: [u32; 4],
    ) -> Result<Arc<Self>, Error> {
        Self::upload(device, queue, pixels, area)
    }

    pub(super) fn require_device(&self, queue: &Queue) -> Result<(), Error> {
        if queue.owns(&self.device) {
            Ok(())
        } else {
            Err(Error::InvalidParameter(
                "proxy belongs to a different GPU device",
            ))
        }
    }

    pub fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source)
    }

    pub fn size(&self) -> [u32; 2] {
        self.raster().size()
    }

    pub(super) fn raster(&self) -> crate::geometry::SourceRaster {
        self.source
            .geometry()
            .expect("a proxy always has a sampled grid")
            .raster()
    }

    pub fn byte_len(&self) -> u64 {
        self.source.byte_len()
    }
}

type Upload = BoxFuture<'static, Result<Arc<GpuSourceProxy>, Error>>;

struct Entry {
    key: SourceKey,
    device: DeviceId,
    proxy: Arc<std::sync::OnceLock<Weak<GpuSourceProxy>>>,
    upload: WeakShared<Upload>,
}

impl Entry {
    fn find(entries: &[Self], queue: &Queue, key: &SourceKey) -> Option<Shared<Upload>> {
        entries
            .iter()
            .filter(|entry| entry.key == *key && queue.owns(&entry.device))
            .find_map(Self::current)
    }

    fn current(&self) -> Option<Shared<Upload>> {
        // The last waiter can finish between these two reads. Publication
        // precedes dropping the future, so check the future first.
        self.upload.upgrade().or_else(|| {
            let proxy = self.proxy.get()?.upgrade()?;
            Some(std::future::ready(Ok(proxy)).boxed().shared())
        })
    }
}

#[derive(Clone)]
pub struct GpuSourceProxies {
    cpu: SourceProxies,
    entries: Arc<Mutex<Vec<Entry>>>,
}

impl GpuSourceProxies {
    pub fn new(cpu: SourceProxies) -> Self {
        Self {
            cpu,
            entries: Default::default(),
        }
    }

    pub fn samples(&self) -> &SourceProxies {
        &self.cpu
    }

    fn current(&self, renderer: &PreviewRenderer, key: &SourceKey) -> Option<Shared<Upload>> {
        Entry::find(&self.entries.lock().unwrap(), renderer.queue(), key)
    }

    /// Check live uploads, memory and disk without requesting info.
    /// A memory hit can be displayed in the selecting pass.
    pub async fn cached(
        &self,
        renderer: &PreviewRenderer,
        key: &SourceKey,
    ) -> Result<Option<Arc<GpuSourceProxy>>, Error> {
        if let Some(upload) = self.current(renderer, key) {
            return upload.await.map(Some);
        }
        if let Some(pixels) = self.cpu.resident(key) {
            return self.upload(renderer, key, pixels, true).await.map(Some);
        }
        let Some(pixels) = self.cpu.cached(key).await? else {
            return Ok(None);
        };
        self.upload(renderer, key, pixels, false).await.map(Some)
    }

    /// A native lease is already available; never wait for a disk lookup.
    pub async fn sample(
        &self,
        renderer: &PreviewRenderer,
        key: &SourceKey,
        source: Arc<CapturedSource>,
    ) -> Result<Arc<GpuSourceProxy>, Error> {
        if let Some(upload) = self.current(renderer, key) {
            return upload.await;
        }
        let pixels = self
            .cpu
            .sample(
                key,
                source,
                crate::photo_acquisition::sample_proxy(renderer.evaluation(), renderer.queue()),
            )
            .await?;
        self.upload(renderer, key, pixels, false).await
    }

    pub(crate) async fn acquire(
        &self,
        renderer: &PreviewRenderer,
        key: &SourceKey,
        priority: Priority,
    ) -> Result<GpuProxyLoad, Error> {
        if let Some(upload) = self.current(renderer, key) {
            return Ok(GpuProxyLoad {
                upload,
                capture: None,
                lookup: None,
            });
        }
        let load = self
            .cpu
            .acquire(
                key.clone(),
                priority,
                crate::photo_acquisition::sample_proxy(renderer.evaluation(), renderer.queue()),
            )
            .await?;
        Ok(GpuProxyLoad {
            upload: self.upload(renderer, key, load.pixels, false),
            capture: load.capture,
            lookup: Some(load.lookup),
        })
    }

    // CPU acquisition has its own joining, priority and cancellation rules. Converge
    // here before upload, including when a different path supplied the samples.
    fn upload(
        &self,
        renderer: &PreviewRenderer,
        key: &SourceKey,
        pixels: Arc<SourceProxy>,
        immediate: bool,
    ) -> Shared<Upload> {
        let mut entries = self.entries.lock().unwrap();
        let queue = renderer.queue().clone();
        if let Some(upload) = Entry::find(&entries, &queue, key) {
            return upload;
        }
        // Upgrade the matching entry before pruning. A liveness check alone
        // cannot reserve an upload while another consumer is releasing it.
        entries.retain(|e| {
            e.upload.upgrade().is_some() || e.proxy.get().is_some_and(|p| p.strong_count() > 0)
        });
        let device = renderer.evaluation().device().clone();
        if !pixels.matches_provenance(key.file(), key.info()) {
            return std::future::ready(Err(Error::Raw(
                "proxy differs from requested source".into(),
            )))
            .boxed()
            .shared();
        }
        let area = key.info().area;
        let live = Arc::new(std::sync::OnceLock::new());
        let published = live.clone();
        let id = queue.device_id();
        let upload = async move {
            let make = move || GpuSourceProxy::upload(&device, &queue, &pixels, area);
            let result = if immediate {
                make()
            } else {
                crate::background::run(move |stop| {
                    if stop.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    make()
                })
                .await
                .map_err(|_| Error::Gpu("source proxy upload panicked".into()))?
            };
            if let Ok(proxy) = &result {
                let _ = published.set(Arc::downgrade(proxy));
            }
            result
        }
        .boxed()
        .shared();
        entries.push(Entry {
            key: key.clone(),
            device: id,
            proxy: live,
            upload: upload.downgrade().unwrap(),
        });
        upload
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{PixelCache, SourceInfo, SourceLoader};

    fn renderer() -> Arc<PreviewRenderer> {
        let (device, queue) = crate::gpu::test_device();
        PreviewRenderer::new(
            crate::evaluation::Context::new(&device, Default::default()),
            queue,
            Arc::new(crate::photographic::stages::look::Looks::new(&device)),
        )
    }

    #[test]
    fn concurrent_consumers_join_the_upload_and_only_live_compatible_inputs_are_reused() {
        let display = renderer();
        let other = renderer();
        let loader = SourceLoader::new();
        let cache = Arc::new(PixelCache::new(0));
        let proxies = GpuSourceProxies::new(SourceProxies::new(
            loader.provider(None),
            cache.clone(),
            None,
        ));
        let matrix = glam::DMat3::IDENTITY;
        let info = SourceInfo::synthetic([0, 0, 8, 8], matrix.to_cols_array_2d());
        let key = SourceKey::new(std::path::Path::new("source.dng"), &info);
        let alias =
            SourceKey::for_load(std::path::Path::new("alias.dng"), key.file().clone(), &info);
        let pixels = Arc::new(SourceProxy::from_cached([8, 8], vec![[1.; 4]; 64], matrix).unwrap());
        cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
        let pause = crate::background::testing::pause();
        let mut first = pollster::block_on(proxies.acquire(&display, &key, Priority::Visible))
            .unwrap()
            .upload;
        assert!((&mut first).now_or_never().is_none());
        let mut waiting = Box::pin(proxies.cached(&display, &alias));
        assert!(
            waiting.as_mut().now_or_never().is_none(),
            "must not do a second synchronous upload"
        );
        drop(first);
        drop(pixels);
        let mut joined = Box::pin(proxies.cached(&display, &key));
        assert!(joined.as_mut().now_or_never().is_none());
        drop(pause);
        let one = pollster::block_on(waiting).unwrap().unwrap();
        let two = pollster::block_on(joined).unwrap().unwrap();
        assert!(Arc::ptr_eq(&one, &two));
        assert!(cache.get_proxy(&key).is_none());
        let cached = |renderer: &PreviewRenderer, key| {
            proxies
                .cached(renderer, key)
                .now_or_never()
                .unwrap()
                .unwrap()
        };
        assert!(cached(&other, &key).is_none());
        let mut changed = info;
        changed.area[0] += 1;
        let different = SourceKey::new(key.path(), &changed);
        assert!(cached(&display, &different).is_none());
        drop(one);
        assert!(Arc::ptr_eq(&two, &cached(&display, &alias).unwrap()));
        drop(two);
        assert!(cached(&display, &key).is_none());
        loader.close();
    }

    #[test]
    fn cancelled_uploads_cannot_hide_a_live_replacement() {
        let display = renderer();
        let loader = SourceLoader::new();
        let cache = Arc::new(PixelCache::new(0));
        let proxies = GpuSourceProxies::new(SourceProxies::new(
            loader.provider(None),
            cache.clone(),
            None,
        ));
        let matrix = glam::DMat3::IDENTITY;
        let info = SourceInfo::synthetic([0, 0, 8, 8], matrix.to_cols_array_2d());
        let key = SourceKey::new(std::path::Path::new("source.dng"), &info);
        let seed = || {
            let pixels =
                Arc::new(SourceProxy::from_cached([8, 8], vec![[1.; 4]; 64], matrix).unwrap());
            cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
            pixels
        };
        let pause = crate::background::testing::pause();
        let pixels = seed();
        let mut upload = pollster::block_on(proxies.acquire(&display, &key, Priority::Visible))
            .unwrap()
            .upload;
        drop(pixels);
        assert!((&mut upload).now_or_never().is_none());
        drop(upload);
        assert!(
            cache.get_proxy(&key).is_none(),
            "the last waiter released the queued samples"
        );
        drop(pause);

        // Model retirement between a pruning pass and insertion of a new upload.
        let retired = proxies.entries.lock().unwrap().pop().unwrap();
        let pixels = seed();
        let replacement = proxies
            .cached(&display, &key)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap();
        drop(pixels);
        proxies.entries.lock().unwrap().insert(0, retired);
        let hit = proxies
            .cached(&display, &key)
            .now_or_never()
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&hit, &replacement));
        loader.close();
    }
}
