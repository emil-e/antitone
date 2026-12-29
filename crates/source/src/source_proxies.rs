//! Reduced, ungraded camera samples for a registered capture.
use crate::{
    CapturedSource, Error, PixelCache, Priority, ProxyLoad, SourceKey, SourceProvider, SourceProxy,
    run_blocking,
};
use std::{sync::Arc, time::Instant};

pub mod disk;
use disk::DiskCache;

#[derive(Clone)]
pub struct SourceProxies {
    sources: Arc<dyn SourceProvider>,
    cache: Arc<PixelCache>,
    disk: Option<DiskCache>,
}

#[derive(Default)]
pub struct Lookup {
    pub source_hit: bool,
    pub disk_hit: bool,
    pub disk_seconds: f64,
}

impl SourceProxies {
    pub fn new(
        sources: Arc<dyn SourceProvider>,
        cache: Arc<PixelCache>,
        disk: Option<DiskCache>,
    ) -> Self {
        Self {
            sources,
            cache,
            disk,
        }
    }

    pub fn disk(&self) -> Option<&DiskCache> {
        self.disk.as_ref()
    }

    /// Immediate access for a caller that can use a resident image in the current pass.
    pub fn resident(&self, key: &SourceKey) -> Option<Arc<SourceProxy>> {
        self.cache.get_proxy(key)
    }

    /// Check memory and disk without decoding the RAW.
    pub async fn cached(&self, key: &SourceKey) -> Result<Option<Arc<SourceProxy>>, Error> {
        self.lookup(key, &mut Lookup::default()).await
    }

    async fn lookup(
        &self,
        key: &SourceKey,
        lookup: &mut Lookup,
    ) -> Result<Option<Arc<SourceProxy>>, Error> {
        if let Some(pixels) = self.resident(key) {
            lookup.source_hit = true;
            return Ok(Some(pixels));
        }
        let Some(disk) = self.disk.clone() else {
            return Ok(None);
        };
        let read = key.clone();
        let started = Instant::now();
        let hit = run_blocking(move || disk.load(&read))
            .await
            .map_err(|_| Error::Unavailable("camera preview cache worker panicked"))?
            .unwrap_or_else(|error| {
                log::debug!(error = error.to_string().as_str(); "camera_preview_disk_miss");
                None
            });
        lookup.disk_seconds = started.elapsed().as_secs_f64();
        lookup.disk_hit = hit.is_some();
        hit.map(|pixels| self.retain(key, pixels)).transpose()
    }

    /// Sample a capture the caller already holds without waiting for disk or loading it again.
    /// Concurrent callers share one worker, which should stop once all waiters depart.
    pub async fn sample(
        &self,
        key: &SourceKey,
        source: Arc<CapturedSource>,
        sample: impl FnOnce(Arc<CapturedSource>, &dyn Fn() -> bool) -> Result<SourceProxy, Error>
        + Send
        + 'static,
    ) -> Result<Arc<SourceProxy>, Error> {
        if !key.matches(&source) {
            return Err(Error::Acquisition(
                "preview source differs from requested capture".into(),
            ));
        }
        if let Some(pixels) = self.resident(key) {
            return Ok(pixels);
        }
        let pixels = source.camera_proxy(sample).await?;
        self.retain(key, pixels)
    }

    fn retain(&self, key: &SourceKey, pixels: Arc<SourceProxy>) -> Result<Arc<SourceProxy>, Error> {
        self.cache.publish_proxy(key.clone(), pixels)
    }

    /// Decode only on a miss. Return the capture as well when this request acquired it.
    pub async fn acquire(
        &self,
        key: SourceKey,
        priority: Priority,
        sample: impl FnOnce(Arc<CapturedSource>, &dyn Fn() -> bool) -> Result<SourceProxy, Error>
        + Send
        + 'static,
    ) -> Result<ProxyLoad, Error> {
        let mut lookup = Lookup::default();
        let (pixels, capture) = match self.lookup(&key, &mut lookup).await? {
            Some(pixels) => (pixels, None),
            None => {
                let source = self.sources.load_source(key.clone(), priority).await?;
                (
                    self.sample(&key, source.clone(), sample).await?,
                    Some(source),
                )
            }
        };
        // A memory hit may have come from sampling a capture, without a disk write.
        if !lookup.disk_hit
            && let Some(disk) = self.disk.clone()
        {
            let write = pixels.clone();
            let started = Instant::now();
            if let Err(error) = run_blocking(move || disk.store_if_missing(&key, &write))
                .await
                .map_err(|_| Error::Unavailable("camera preview storage worker panicked"))?
            {
                log::warn!(error = error.to_string().as_str(); "camera_preview_disk_write_failed");
            }
            lookup.disk_seconds += started.elapsed().as_secs_f64();
        }
        Ok(ProxyLoad {
            pixels,
            capture,
            lookup,
        })
    }
}
