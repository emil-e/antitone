//! Photographic and camera acquisition over the same document-scoped provider.
use crate::{
    capture::{CaptureProvider, CaptureProxies, PixelCache, capture_proxies::disk::DiskCache},
    photo_acquisition::Photos,
    rendering::preview::GpuCaptureProxies,
};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Acquisition {
    #[cfg(test)]
    pub(crate) cache: Arc<PixelCache>,
    pub(crate) photos: Photos,
    pub(crate) proxies: GpuCaptureProxies,
}

impl Acquisition {
    pub(crate) fn new(
        backend: Arc<dyn CaptureProvider>,
        cache: Arc<PixelCache>,
        disk: Option<DiskCache>,
    ) -> Self {
        let captures = cache.provider(backend);
        Self {
            #[cfg(test)]
            cache: cache.clone(),
            proxies: GpuCaptureProxies::new(CaptureProxies::new(captures.clone(), cache, disk)),
            photos: Photos { captures },
        }
    }
}
