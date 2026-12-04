use super::{
    Acquisition, PreviewFuture, PreviewLoader, PreviewResult, Priority, SourceCache, SourceFuture,
    SourceKey, SourceProvider,
};
use crate::{Error, scan::CameraPixels};
use std::sync::Arc;

struct CachedProvider {
    cache: Arc<SourceCache>,
    backend: Arc<dyn SourceProvider>,
}

impl super::SourceLoader {
    pub fn provider(&self, cache: Option<Arc<SourceCache>>) -> Arc<dyn SourceProvider> {
        let backend: Arc<dyn SourceProvider> = Arc::new(self.clone());
        match cache {
            Some(cache) => cache.provider(backend),
            None => backend,
        }
    }
}

impl SourceCache {
    /// Bind acquisition to the retention owner. Physical jobs receive only captured inputs.
    pub fn provider(self: &Arc<Self>, backend: Arc<dyn SourceProvider>) -> Arc<dyn SourceProvider> {
        Arc::new(CachedProvider {
            cache: self.clone(),
            backend,
        })
    }
}

impl SourceProvider for CachedProvider {
    fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_> {
        Box::pin(async move {
            if let Some(source) = self.cache.get(&key) {
                return Ok(source);
            }
            let source = self.backend.load_source(key.clone(), priority).await?;
            if !key.matches(&source) {
                return Err(Error::Project(
                    "developed source differs from requested development".into(),
                ));
            }
            Ok(self
                .cache
                .publish_source(key, source.clone())?
                .unwrap_or(source))
        })
    }

    fn available_proxy(&self, key: &SourceKey) -> Option<Arc<CameraPixels>> {
        self.cache.get_proxy(key)
    }

    fn load_proxy(&self, key: SourceKey, priority: Priority) -> Acquisition<'_, Arc<CameraPixels>> {
        Box::pin(proxy(self, Some(&self.cache), key, priority))
    }

    fn load_preview(&self, key: SourceKey) -> PreviewFuture<'_> {
        Box::pin(async move {
            if let Some(preview) = self.cache.get_preview(key.file()) {
                return Ok(Some(preview));
            }
            let file = key.file().clone();
            let result = self.backend.load_preview(key).await;
            retain_preview(&self.cache, file, &result);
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

fn retain_preview(cache: &SourceCache, file: super::FileKey, result: &PreviewResult) {
    if let Ok(Some(preview)) = result
        && let Err(error) = cache.publish_preview(file, preview.clone())
    {
        log::warn!(error = error.to_string().as_str(); "preview_cache_publication_failed");
    }
}

pub(super) async fn proxy<P: SourceProvider + ?Sized>(
    provider: &P,
    cache: Option<&SourceCache>,
    key: SourceKey,
    priority: Priority,
) -> Result<Arc<CameraPixels>, Error> {
    if let Some(proxy) = cache.and_then(|cache| cache.get_proxy(&key)) {
        return Ok(proxy);
    }
    let source = provider.load_source(key.clone(), priority).await?;
    if !key.matches(&source) {
        return Err(Error::Project(
            "proxy source differs from requested development".into(),
        ));
    }
    let proxy = crate::background::run(move |_| CameraPixels::from_source(&source).map(Arc::new))
        .await
        .map_err(|_| Error::UnusableSample("proxy preparation panicked"))??;
    if let Some(cache) = cache {
        cache.publish_proxy(key, proxy.clone())?;
    }
    Ok(proxy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{scan::DevelopedSource, source::Development};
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
        let scan = DevelopedSource::open(file.path(), Some([1.; 4])).unwrap();
        let development =
            Development::from_developed(&scan, crate::project::DevelopmentWhiteBalance::AsShot)
                .unwrap();
        let key = SourceKey::capture(file.path(), &development).unwrap();
        let backend = Arc::new(Backend {
            source: scan.clone(),
            calls: AtomicUsize::new(0),
        });
        let cache = Arc::new(SourceCache::new(1 << 20));
        let owner = Arc::downgrade(&cache);
        let scoped: Arc<dyn SourceProvider> = cache.provider(backend.clone());
        let cacheless: Arc<dyn SourceProvider> = backend.clone();
        drop(cache);
        assert!(
            owner.upgrade().is_some(),
            "the scoped provider owns its retention"
        );
        let load = |provider: &dyn SourceProvider| {
            futures_lite::future::block_on(provider.load_source(key.clone(), Priority::Foreground))
        };
        let first = load(scoped.as_ref()).unwrap();
        let reused = load(scoped.as_ref()).unwrap();
        assert!(Arc::ptr_eq(&first, &reused));
        assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
        let proxy =
            futures_lite::future::block_on(scoped.load_proxy(key.clone(), Priority::Foreground))
                .unwrap();
        let reused_proxy =
            futures_lite::future::block_on(scoped.load_proxy(key.clone(), Priority::Foreground))
                .unwrap();
        assert!(Arc::ptr_eq(&proxy, &reused_proxy));
        assert_eq!(
            backend.calls.load(Ordering::SeqCst),
            1,
            "proxy preparation reuses acquired native pixels"
        );
        let pixels = Arc::downgrade(&proxy);
        drop(reused_proxy);
        drop(scoped);
        assert!(
            owner.upgrade().is_none(),
            "pixel leases do not retain the cache"
        );
        assert!(!proxy.pixels.is_empty());
        drop(proxy);
        assert!(
            pixels.upgrade().is_none(),
            "only the scoped cache and consumer retained the proxy"
        );
        assert!(Arc::ptr_eq(&load(cacheless.as_ref()).unwrap(), &first));
        assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    }
}
