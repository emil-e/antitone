//! Photographic and camera acquisition over the same document-scoped provider.
use crate::{
    photo_acquisition::Photos,
    rendering::preview::GpuSourceProxies,
    source::{PixelCache, SourceProvider, SourceProxies, source_proxies::disk::DiskCache},
};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Acquisition {
    #[cfg(test)]
    pub(crate) cache: Arc<PixelCache>,
    pub(crate) photos: Photos,
    pub(crate) proxies: GpuSourceProxies,
}

impl Acquisition {
    pub(crate) fn new(
        backend: Arc<dyn SourceProvider>,
        cache: Arc<PixelCache>,
        disk: Option<DiskCache>,
    ) -> Self {
        let sources = cache.provider(backend);
        Self {
            #[cfg(test)]
            cache: cache.clone(),
            proxies: GpuSourceProxies::new(SourceProxies::new(sources.clone(), cache, disk)),
            photos: Photos { sources },
        }
    }
}
