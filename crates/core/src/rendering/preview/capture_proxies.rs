//! Device-local, ungraded samples. Only consumers own uploads and in-flight work.
use super::PreviewRenderer;
#[cfg(test)]
use crate::capture::CaptureProxy;
use crate::{
    Error,
    capture::{CaptureProxies, LoadedCapture, Priority, capture_proxies::Lookup},
    gpu::submission::{DeviceId, Queue},
    photo_acquisition::proxy::ProxySamples,
    photographic::camera::{ProcessingSource, SourceGeometry, identity::Identity},
    source_recipe::{Inputs, SourceKey},
};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};
use std::sync::{Arc, Mutex, Weak};

pub(crate) struct GpuProxyLoad {
    pub upload: Shared<Upload>,
    pub capture: Option<Arc<LoadedCapture>>,
    pub lookup: Option<Lookup>,
}

pub struct GpuCaptureProxy {
    device: DeviceId,
    pub(crate) source: Arc<ProcessingSource>,
    pub(crate) identity: Identity,
}

impl GpuCaptureProxy {
    fn upload(
        device: &wgpu::Device,
        queue: &Queue,
        pixels: &ProxySamples,
        area: [u32; 4],
        identity: Identity,
    ) -> Result<Arc<Self>, Error> {
        let size = pixels.dimensions();
        let geometry = SourceGeometry::new(area, size)?;
        let light = pixels.light();
        let source = if pixels.is_constructed() {
            ProcessingSource::new_constructed(
                device,
                &light,
                pixels.camera_to_ap1(),
                Some(geometry),
            )?
        } else {
            ProcessingSource::new_continuous(
                device,
                &light,
                pixels.camera_to_ap1(),
                Some(geometry),
            )?
        };
        Ok(Arc::new(Self {
            device: queue.device_id(),
            source: Arc::new(source),
            identity,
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
        pixels: &CaptureProxy,
        area: [u32; 4],
    ) -> Result<Arc<Self>, Error> {
        let samples = ProxySamples::from_capture(Arc::new(pixels.clone()));
        Self::upload(device, queue, &samples, area, Identity::proxy(pixels))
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

type Upload = BoxFuture<'static, Result<Arc<GpuCaptureProxy>, Error>>;

struct Entry {
    key: SourceKey,
    device: DeviceId,
    proxy: Arc<std::sync::OnceLock<Weak<GpuCaptureProxy>>>,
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
pub struct GpuCaptureProxies {
    cpu: CaptureProxies,
    entries: Arc<Mutex<Vec<Entry>>>,
}

impl GpuCaptureProxies {
    pub fn new(cpu: CaptureProxies) -> Self {
        Self {
            cpu,
            entries: Default::default(),
        }
    }

    pub fn samples(&self) -> &CaptureProxies {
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
        key: &(impl Clone + Into<SourceKey>),
    ) -> Result<Option<Arc<GpuCaptureProxy>>, Error> {
        let key = key.clone().into();
        if let Some(upload) = self.current(renderer, &key) {
            return upload.await.map(Some);
        }
        if let Inputs::Capture(capture) = key.inputs()
            && let Some(pixels) = self.cpu.resident(capture)
        {
            return self
                .upload(renderer, &key, ProxySamples::from_capture(pixels), true)
                .await
                .map(Some);
        }
        let Some(pixels) = crate::photo_acquisition::proxy::cached_samples(&self.cpu, &key).await?
        else {
            return Ok(None);
        };
        self.upload(renderer, &key, pixels, false).await.map(Some)
    }

    pub fn has_resident_samples(&self, key: &SourceKey) -> bool {
        key.inputs()
            .leaves()
            .all(|key| self.cpu.resident(key).is_some())
    }

    pub(crate) async fn acquire(
        &self,
        renderer: &PreviewRenderer,
        key: &(impl Clone + Into<SourceKey>),
        priority: Priority,
    ) -> Result<GpuProxyLoad, Error> {
        let key = key.clone().into();
        if let Some(upload) = self.current(renderer, &key) {
            return Ok(GpuProxyLoad {
                upload,
                capture: None,
                lookup: None,
            });
        }
        let load = crate::photo_acquisition::proxy::acquire_samples(
            &self.cpu,
            &key,
            priority,
            renderer.evaluation(),
            renderer.queue(),
        )
        .await?;
        Ok(GpuProxyLoad {
            upload: self.upload(renderer, &key, load.pixels, false),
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
        pixels: ProxySamples,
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
        if !pixels.matches_key(key) {
            return std::future::ready(Err(Error::Raw(
                "proxy differs from requested source".into(),
            )))
            .boxed()
            .shared();
        }
        let area = key.info().area;
        let identity = pixels.identity();
        let live = Arc::new(std::sync::OnceLock::new());
        let published = live.clone();
        let id = queue.device_id();
        let upload = async move {
            let make = move || GpuCaptureProxy::upload(&device, &queue, &pixels, area, identity);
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
    use crate::capture::{CaptureInfo, CaptureKey, CaptureLoader, PixelCache};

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
        let loader = CaptureLoader::new();
        let cache = Arc::new(PixelCache::new(0));
        let proxies = GpuCaptureProxies::new(CaptureProxies::new(
            loader.provider(None),
            cache.clone(),
            None,
        ));
        let matrix = glam::DMat3::IDENTITY;
        let info = CaptureInfo::synthetic([0, 0, 8, 8], matrix.to_cols_array_2d());
        let key = CaptureKey::new(std::path::Path::new("source.dng"), &info);
        let alias =
            CaptureKey::for_load(std::path::Path::new("alias.dng"), key.file().clone(), &info);
        let pixels =
            Arc::new(CaptureProxy::from_cached([8, 8], vec![[1.; 4]; 64], matrix).unwrap());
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
        let different = CaptureKey::new(key.path(), &changed);
        assert!(cached(&display, &different).is_none());
        drop(one);
        assert!(Arc::ptr_eq(&two, &cached(&display, &alias).unwrap()));
        drop(two);
        assert!(cached(&display, &key).is_none());
        loader.close();
    }

    #[test]
    fn constructed_proxy_upload_preserves_sums_above_the_physical_proxy_limit() {
        let display = renderer();
        let loader = CaptureLoader::new();
        let cache = Arc::new(PixelCache::new(0));
        let proxies = GpuCaptureProxies::new(CaptureProxies::new(
            loader.provider(None),
            cache.clone(),
            None,
        ));
        let info = CaptureInfo::synthetic([2, 3, 1, 1], glam::DMat3::IDENTITY.to_cols_array_2d());
        let keys = ["red.dng", "green.dng", "blue.dng"]
            .map(|path| CaptureKey::new(std::path::Path::new(path), &info));
        let pixels = keys.each_ref().map(|key| {
            let pixels = Arc::new(
                CaptureProxy::from_cached(
                    [1, 1],
                    vec![[100., 100., 100., 0.]],
                    glam::DMat3::IDENTITY,
                )
                .unwrap(),
            );
            cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
            pixels
        });
        let key = SourceKey::new(Inputs::Rgb(Box::new(keys.map(Inputs::Capture)))).unwrap();
        let proxy = pollster::block_on(proxies.cached(&display, &key))
            .unwrap()
            .unwrap();
        assert_eq!(proxy.source.source_gain(), 300.);
        assert_eq!(
            proxy.source.camera_matrix(),
            crate::capture::camera_basis::srgb_to_ap1()
        );
        let resident = crate::photographic::graph::resident::raster(&proxy.source, proxy.size());
        let light =
            crate::photographic::graph::resident::camera_light(&proxy.source, resident).unwrap();
        let request = display
            .evaluation()
            .request(
                light.clone(),
                crate::evaluation::Region {
                    bounds: light.domain().finite().unwrap(),
                    grid: light.domain().grid,
                },
                crate::evaluation::Tiling { tile: [1, 1] },
            )
            .unwrap();
        let mut readback = Vec::new();
        display
            .evaluation()
            .read(
                display.queue(),
                &request,
                || false,
                |_, pixels| {
                    readback.extend_from_slice(pixels);
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(readback, vec![[300., 300., 300., 0.]]);
        drop(pixels);
        assert!(
            key.inputs()
                .leaves()
                .all(|key| cache.get_proxy(key).is_none())
        );
        loader.close();
    }

    #[test]
    fn composite_uploads_include_every_ordered_recursive_input_and_release_their_samples() {
        let display = renderer();
        let loader = CaptureLoader::new();
        let cache = Arc::new(PixelCache::new(0));
        let proxies = GpuCaptureProxies::new(CaptureProxies::new(
            loader.provider(None),
            cache.clone(),
            None,
        ));
        let info = CaptureInfo::synthetic([2, 3, 1, 1], glam::DMat3::IDENTITY.to_cols_array_2d());
        let keys = ["red.dng", "green.dng", "blue.dng", "replacement.dng"]
            .map(|path| CaptureKey::new(std::path::Path::new(path), &info));
        let pixels = keys
            .iter()
            .map(|key| {
                let pixels = Arc::new(
                    CaptureProxy::from_cached(
                        [1, 1],
                        vec![[1., 2., 3., 0.]],
                        glam::DMat3::IDENTITY,
                    )
                    .unwrap(),
                );
                cache.publish_proxy(key.clone(), pixels.clone()).unwrap();
                pixels
            })
            .collect::<Vec<_>>();
        let leaf = |i: usize| Inputs::Capture(keys[i].clone());
        let source =
            |middle| SourceKey::new(Inputs::Rgb(Box::new([leaf(0), middle, leaf(2)]))).unwrap();
        let key = source(Inputs::Rgb(Box::new([leaf(0), leaf(1), leaf(2)])));
        let first = pollster::block_on(proxies.cached(&display, &key))
            .unwrap()
            .unwrap();
        let hit = pollster::block_on(proxies.cached(&display, &key))
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&first, &hit));
        assert!(matches!(&first.identity, Identity::Source(known) if known == &key));
        let changed = source(Inputs::Rgb(Box::new([leaf(0), leaf(3), leaf(2)])));
        let changed = pollster::block_on(proxies.cached(&display, &changed))
            .unwrap()
            .unwrap();
        assert!(
            !first.same_source(&changed),
            "a changed nested non-first leaf must not hit"
        );
        let reordered = source(Inputs::Rgb(Box::new([leaf(0), leaf(2), leaf(1)])));
        let reordered = pollster::block_on(proxies.cached(&display, &reordered))
            .unwrap()
            .unwrap();
        assert!(
            !first.same_source(&reordered),
            "input order participates in source identity"
        );
        assert!(
            !first.same_source(
                &pollster::block_on(proxies.cached(&display, &keys[0]))
                    .unwrap()
                    .unwrap()
            )
        );
        drop(pixels);
        assert!(keys.iter().all(|key| cache.get_proxy(key).is_none()));
        let live = Arc::downgrade(&first);
        drop(first);
        drop(hit);
        assert!(
            live.upgrade().is_none(),
            "the shared-upload index must not retain composites"
        );
        assert!(
            pollster::block_on(proxies.cached(&display, &key))
                .unwrap()
                .is_none()
        );
        loader.close();
    }

    #[test]
    fn cancelled_uploads_cannot_hide_a_live_replacement() {
        let display = renderer();
        let loader = CaptureLoader::new();
        let cache = Arc::new(PixelCache::new(0));
        let proxies = GpuCaptureProxies::new(CaptureProxies::new(
            loader.provider(None),
            cache.clone(),
            None,
        ));
        let matrix = glam::DMat3::IDENTITY;
        let info = CaptureInfo::synthetic([0, 0, 8, 8], matrix.to_cols_array_2d());
        let key = CaptureKey::new(std::path::Path::new("source.dng"), &info);
        let seed = || {
            let pixels =
                Arc::new(CaptureProxy::from_cached([8, 8], vec![[1.; 4]; 64], matrix).unwrap());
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
