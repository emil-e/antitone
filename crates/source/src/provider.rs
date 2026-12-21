use super::{
    Error, InspectedHeader, InspectionRequest, PixelCache, PreviewFuture, PreviewLoader,
    PreviewResult, Priority, SourceFuture, SourceKey, SourceProvider,
};
use futures_util::future::BoxFuture;
use std::sync::Arc;

/// Decorates a provider with shared header facts and, outside export, pixel retention.
struct SourceCache {
    headers: Arc<super::header::Headers>,
    pixels: Option<Arc<PixelCache>>,
    backend: Arc<dyn SourceProvider>,
}

impl super::SourceLoader {
    pub fn provider(&self, cache: Option<Arc<PixelCache>>) -> Arc<dyn SourceProvider> {
        let backend: Arc<dyn SourceProvider> = Arc::new(self.clone());
        match cache {
            Some(cache) => cache.provider(backend),
            None => backend,
        }
    }
}

impl PixelCache {
    /// Bind acquisition to the retention owner. Physical jobs receive only captured inputs.
    pub fn provider(self: &Arc<Self>, backend: Arc<dyn SourceProvider>) -> Arc<dyn SourceProvider> {
        Arc::new(SourceCache {
            headers: self.headers.clone(),
            pixels: Some(self.clone()),
            backend,
        })
    }

    /// Join document header work without consulting or filling its optional pixel cache.
    pub fn provider_without_pixel_retention(
        self: &Arc<Self>,
        backend: Arc<dyn SourceProvider>,
    ) -> Arc<dyn SourceProvider> {
        Arc::new(SourceCache {
            headers: self.headers.clone(),
            pixels: None,
            backend,
        })
    }
}

impl SourceProvider for SourceCache {
    fn inspect(&self, request: InspectionRequest) -> BoxFuture<'_, Result<InspectedHeader, Error>> {
        Box::pin(self.headers.inspect(request, |request| {
            let backend = self.backend.clone();
            Box::pin(async move { backend.inspect(request).await })
        }))
    }

    fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_> {
        let Some(pixels) = &self.pixels else {
            return self.backend.load_source(key, priority);
        };
        Box::pin(async move {
            if let Some(source) = pixels.get(&key) {
                return Ok(source);
            }
            let source = self.backend.load_source(key.clone(), priority).await?;
            if !key.matches(&source) {
                return Err(Error::Acquisition(
                    "developed source differs from requested development".into(),
                ));
            }
            Ok(pixels
                .publish_source(key, source.clone())?
                .unwrap_or(source))
        })
    }

    fn known_viewing(&self, key: &SourceKey) -> Option<crate::SourcePreview> {
        self.headers.viewing(key)
    }

    fn load_preview(&self, key: SourceKey) -> PreviewFuture<'_> {
        let Some(pixels) = &self.pixels else {
            return self.backend.load_preview(key);
        };
        Box::pin(async move {
            if let Some(preview) = pixels.get_preview(key.file()) {
                return Ok(Some(preview));
            }
            let file = key.file().clone();
            let result = self.backend.load_preview(key).await;
            retain_preview(pixels, file, &result);
            result
        })
    }
}

pub(super) async fn preview(loader: &PreviewLoader, key: SourceKey) -> PreviewResult {
    let file = key.file().clone();
    let development = key.development().clone();
    let path = key.path().to_owned();
    let read = move || crate::embedded_preview::read(&path, &development);
    loader.load(file, read).await
}

fn retain_preview(cache: &PixelCache, file: super::FileKey, result: &PreviewResult) {
    if let Ok(Some(preview)) = result
        && let Err(error) = cache.publish_preview(file, preview.clone())
    {
        log::warn!(error = error.to_string().as_str(); "preview_cache_publication_failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CameraPreviews, DevelopedSource, Development};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Backend {
        source: Arc<DevelopedSource>,
        calls: AtomicUsize,
    }
    impl SourceProvider for Backend {
        fn load_source(&self, _: SourceKey, _: Priority) -> SourceFuture<'_> {
            Box::pin(async {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(self.source.clone())
            })
        }
    }

    #[test]
    fn scoped_and_cacheless_providers_share_one_acquisition_contract_without_sharing_retention() {
        let file = crate::raw::fixture::bayer_dng();
        let scan = DevelopedSource::open_fixture(file.path(), Some([1.; 4])).unwrap();
        let development =
            Development::from_developed(&scan, crate::DevelopmentWhiteBalance::AsShot).unwrap();
        let key = SourceKey::capture(file.path(), &development).unwrap();
        let backend = Arc::new(Backend {
            source: scan.clone(),
            calls: AtomicUsize::new(0),
        });
        let cache = Arc::new(PixelCache::new(1 << 20));
        let owner = Arc::downgrade(&cache);
        let scoped: Arc<dyn SourceProvider> = cache.provider(backend.clone());
        let cacheless: Arc<dyn SourceProvider> = backend.clone();
        drop(cache);
        let pixels = owner
            .upgrade()
            .expect("the scoped provider owns its retention");
        let load = |provider: &dyn SourceProvider| {
            futures_lite::future::block_on(provider.load_source(key.clone(), Priority::Foreground))
        };
        let first = load(scoped.as_ref()).unwrap();
        let reused = load(scoped.as_ref()).unwrap();
        assert!(Arc::ptr_eq(&first, &reused));
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        let previews = CameraPreviews::new(scoped.clone(), pixels, None);
        let acquire = || {
            futures_lite::future::block_on(previews.acquire(key.clone(), Priority::Foreground))
                .unwrap()
        };
        let proxy = acquire();
        let reused_proxy = acquire();
        assert!(Arc::ptr_eq(proxy.developed.as_ref().unwrap(), &first));
        assert!(reused_proxy.developed.is_none());
        let proxy = proxy.pixels;
        assert!(Arc::ptr_eq(&proxy, &reused_proxy.pixels));
        assert_eq!(
            backend.calls.load(Ordering::SeqCst),
            1,
            "proxy preparation reuses acquired native pixels"
        );
        let pixels = Arc::downgrade(&proxy);
        drop((reused_proxy, previews, scoped));
        assert!(
            owner.upgrade().is_none(),
            "pixel leases do not retain the cache"
        );
        assert!(!proxy.encoded().is_empty());
        drop(proxy);
        assert!(
            pixels.upgrade().is_none(),
            "only the scoped cache and consumer retained the proxy"
        );
        assert!(Arc::ptr_eq(&load(cacheless.as_ref()).unwrap(), &first));
        assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    }
}
