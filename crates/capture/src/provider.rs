use super::{
    CaptureFuture, CaptureKey, CaptureProvider, Error, InspectedHeader, InspectionRequest,
    PixelCache, PreviewFuture, PreviewLoader, PreviewResult, Priority,
};
use futures_util::future::BoxFuture;
use std::sync::Arc;

/// Decorates a provider with shared header facts and, outside export, pixel retention.
struct CaptureCache {
    headers: Arc<super::header::Headers>,
    pixels: Option<Arc<PixelCache>>,
    backend: Arc<dyn CaptureProvider>,
}

impl super::CaptureLoader {
    pub fn provider(&self, cache: Option<Arc<PixelCache>>) -> Arc<dyn CaptureProvider> {
        let backend: Arc<dyn CaptureProvider> = Arc::new(self.clone());
        match cache {
            Some(cache) => cache.provider(backend),
            None => backend,
        }
    }
}

impl PixelCache {
    /// Bind acquisition to the retention owner. Physical jobs receive only captured inputs.
    pub fn provider(
        self: &Arc<Self>,
        backend: Arc<dyn CaptureProvider>,
    ) -> Arc<dyn CaptureProvider> {
        Arc::new(CaptureCache {
            headers: self.headers.clone(),
            pixels: Some(self.clone()),
            backend,
        })
    }

    /// Join document header work without consulting or filling its optional pixel cache.
    pub fn provider_without_pixel_retention(
        self: &Arc<Self>,
        backend: Arc<dyn CaptureProvider>,
    ) -> Arc<dyn CaptureProvider> {
        Arc::new(CaptureCache {
            headers: self.headers.clone(),
            pixels: None,
            backend,
        })
    }
}

impl CaptureProvider for CaptureCache {
    fn inspect(&self, request: InspectionRequest) -> BoxFuture<'_, Result<InspectedHeader, Error>> {
        Box::pin(self.headers.inspect(request, |request| {
            let backend = self.backend.clone();
            Box::pin(async move { backend.inspect(request).await })
        }))
    }

    fn load_capture(&self, key: CaptureKey, priority: Priority) -> CaptureFuture<'_> {
        let Some(pixels) = &self.pixels else {
            return self.backend.load_capture(key, priority);
        };
        Box::pin(async move {
            if let Some(capture) = pixels.get(&key) {
                return Ok(capture);
            }
            let capture = self.backend.load_capture(key.clone(), priority).await?;
            pixels.publish_capture(key, capture)
        })
    }

    fn load_preview(&self, key: CaptureKey) -> PreviewFuture<'_> {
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

pub(super) async fn preview(loader: &PreviewLoader, key: CaptureKey) -> PreviewResult {
    let file = key.file().clone();
    loader
        .load(file, move || {
            crate::embedded_preview::read(key.path(), key.info())
        })
        .await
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
    use crate::{CaptureProxies, LoadedCapture, pixels::fixture_proxy};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Backend {
        capture: Arc<LoadedCapture>,
        calls: AtomicUsize,
    }
    impl CaptureProvider for Backend {
        fn load_capture(&self, _: CaptureKey, _: Priority) -> CaptureFuture<'_> {
            Box::pin(async {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(self.capture.clone())
            })
        }
    }

    #[test]
    fn scoped_and_cacheless_providers_share_one_acquisition_contract_without_sharing_retention() {
        let file = crate::raw_fixture::bayer_dng();
        let scan = LoadedCapture::open(file.path()).unwrap();
        let key = CaptureKey::capture(file.path(), scan.info()).unwrap();
        let backend = Arc::new(Backend {
            capture: scan.clone(),
            calls: AtomicUsize::new(0),
        });
        let cache = Arc::new(PixelCache::new(1 << 20));
        let owner = Arc::downgrade(&cache);
        let scoped: Arc<dyn CaptureProvider> = cache.provider(backend.clone());
        let cacheless: Arc<dyn CaptureProvider> = backend.clone();
        drop(cache);
        let pixels = owner
            .upgrade()
            .expect("the scoped provider owns its retention");
        let load = |provider: &dyn CaptureProvider| {
            futures_lite::future::block_on(provider.load_capture(key.clone(), Priority::Foreground))
        };
        let first = load(scoped.as_ref()).unwrap();
        let reused = load(scoped.as_ref()).unwrap();
        assert!(Arc::ptr_eq(&first, &reused));
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        let proxies = CaptureProxies::new(scoped.clone(), pixels, None);
        let acquire = || {
            futures_lite::future::block_on(proxies.acquire(
                key.clone(),
                Priority::Foreground,
                |capture, _| fixture_proxy(capture),
            ))
            .unwrap()
        };
        let proxy = acquire();
        let reused_proxy = acquire();
        assert!(Arc::ptr_eq(proxy.capture.as_ref().unwrap(), &first));
        assert!(reused_proxy.capture.is_none());
        let proxy = proxy.pixels;
        assert!(Arc::ptr_eq(&proxy, &reused_proxy.pixels));
        assert_eq!(
            backend.calls.load(Ordering::SeqCst),
            1,
            "proxy preparation reuses acquired native pixels"
        );
        let pixels = Arc::downgrade(&proxy);
        drop((reused_proxy, proxies, scoped));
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
