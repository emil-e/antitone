//! Reduced, ungraded camera samples for a resolved source development.
use crate::{
    CameraPixels, DevelopedSource, Error, PixelCache, Priority, ProxyLoad, SourceKey,
    SourceProvider, run_blocking,
};
use std::{sync::Arc, time::Instant};

pub mod disk;
use disk::DiskCache;

#[derive(Clone)]
pub struct CameraPreviews {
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

impl CameraPreviews {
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

    /// Keep a consumer's samples resident independently of optional retention.
    pub fn protect(&self, key: &SourceKey) -> crate::ProxyProtection {
        self.cache.protect_proxies(vec![key.clone()])
    }

    /// Immediate access for a caller that can use a resident image in the current pass.
    pub fn resident(&self, key: &SourceKey) -> Option<Arc<CameraPixels>> {
        self.cache.get_proxy(key)
    }

    /// Check memory and disk without starting RAW development.
    pub async fn cached(&self, key: &SourceKey) -> Result<Option<Arc<CameraPixels>>, Error> {
        self.lookup(key, &mut Lookup::default()).await
    }

    async fn lookup(
        &self,
        key: &SourceKey,
        lookup: &mut Lookup,
    ) -> Result<Option<Arc<CameraPixels>>, Error> {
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

    /// Sample a development the caller already holds without waiting for disk or loading it again.
    pub async fn sample(
        &self,
        key: &SourceKey,
        source: Arc<DevelopedSource>,
    ) -> Result<Arc<CameraPixels>, Error> {
        if !key.matches(&source) || source.identity().file() != key.file().path() {
            return Err(Error::Acquisition(
                "preview source differs from requested development".into(),
            ));
        }
        if let Some(pixels) = self.resident(key) {
            return Ok(pixels);
        }
        let pixels = run_blocking(move || source.camera_proxy())
            .await
            .map_err(|_| Error::Unavailable("camera preview sampling panicked"))??;
        self.retain(key, pixels)
    }

    fn retain(
        &self,
        key: &SourceKey,
        pixels: Arc<CameraPixels>,
    ) -> Result<Arc<CameraPixels>, Error> {
        Ok(self
            .cache
            .publish_proxy(key.clone(), pixels.clone())?
            .unwrap_or(pixels))
    }

    /// Develop only on a miss. Return the native lease as well when this request acquired it.
    pub async fn acquire(&self, key: SourceKey, priority: Priority) -> Result<ProxyLoad, Error> {
        let mut lookup = Lookup::default();
        let (pixels, developed) = match self.lookup(&key, &mut lookup).await? {
            Some(pixels) => (pixels, None),
            None => {
                let source = self.sources.load_source(key.clone(), priority).await?;
                (self.sample(&key, source.clone()).await?, Some(source))
            }
        };
        // A memory hit may have come from sampling a native lease, without a disk write.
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
            developed,
            lookup,
        })
    }
}
