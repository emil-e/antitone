//! Reduced, ungraded camera samples for a registered capture.
use crate::{
    CaptureKey, CaptureProvider, CaptureProxy, Error, LoadedCapture, PixelCache, Priority,
    ProxyLoad, run_blocking,
};
use std::{sync::Arc, time::Instant};

pub mod disk;
use disk::DiskCache;

#[derive(Clone)]
pub struct CaptureProxies {
    captures: Arc<dyn CaptureProvider>,
    cache: Arc<PixelCache>,
    disk: Option<DiskCache>,
}

#[derive(Default)]
pub struct Lookup {
    pub capture_hit: bool,
    pub disk_hit: bool,
    pub disk_seconds: f64,
}

impl CaptureProxies {
    pub fn new(
        captures: Arc<dyn CaptureProvider>,
        cache: Arc<PixelCache>,
        disk: Option<DiskCache>,
    ) -> Self {
        Self {
            captures,
            cache,
            disk,
        }
    }

    pub fn disk(&self) -> Option<&DiskCache> {
        self.disk.as_ref()
    }

    /// Immediate access for a caller that can use a resident image in the current pass.
    pub fn resident(&self, key: &CaptureKey) -> Option<Arc<CaptureProxy>> {
        self.cache.get_proxy(key)
    }

    /// Check memory and disk without decoding the RAW.
    pub async fn cached(&self, key: &CaptureKey) -> Result<Option<Arc<CaptureProxy>>, Error> {
        self.lookup(key, &mut Lookup::default()).await
    }

    async fn lookup(
        &self,
        key: &CaptureKey,
        lookup: &mut Lookup,
    ) -> Result<Option<Arc<CaptureProxy>>, Error> {
        if let Some(pixels) = self.resident(key) {
            lookup.capture_hit = true;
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
        key: &CaptureKey,
        capture: Arc<LoadedCapture>,
        sample: impl FnOnce(Arc<LoadedCapture>, &dyn Fn() -> bool) -> Result<CaptureProxy, Error>
        + Send
        + 'static,
    ) -> Result<Arc<CaptureProxy>, Error> {
        if !key.matches(&capture) {
            return Err(Error::Acquisition(
                "preview source differs from requested capture".into(),
            ));
        }
        if let Some(pixels) = self.resident(key) {
            return Ok(pixels);
        }
        let pixels = capture.camera_proxy(sample).await?;
        self.retain(key, pixels)
    }

    fn retain(
        &self,
        key: &CaptureKey,
        pixels: Arc<CaptureProxy>,
    ) -> Result<Arc<CaptureProxy>, Error> {
        self.cache.publish_proxy(key.clone(), pixels)
    }

    /// Decode only on a miss. Return the capture as well when this request acquired it.
    pub async fn acquire(
        &self,
        key: CaptureKey,
        priority: Priority,
        sample: impl FnOnce(Arc<LoadedCapture>, &dyn Fn() -> bool) -> Result<CaptureProxy, Error>
        + Send
        + 'static,
    ) -> Result<ProxyLoad, Error> {
        let mut lookup = Lookup::default();
        let (pixels, capture) = match self.lookup(&key, &mut lookup).await? {
            Some(pixels) => (pixels, None),
            None => {
                let capture = self.captures.load_capture(key.clone(), priority).await?;
                (
                    self.sample(&key, capture.clone(), sample).await?,
                    Some(capture),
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
