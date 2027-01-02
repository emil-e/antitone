use crate::{CaptureInfo, CaptureKey, Error, FileKey};
use antitone_raw::{
    Rect,
    capture::{self, Capture},
};
use futures_util::{
    FutureExt,
    future::{BoxFuture, WeakShared},
};
use glam::DMat3;
use std::{
    path::Path,
    sync::{Arc, Mutex, Weak},
};

#[path = "camera_identity.rs"]
mod camera_identity;
pub use camera_identity::CameraIdentity;

type Result<T> = std::result::Result<T, Error>;

/// Immutable sensor data and its registered identity. The decoder has been released;
/// photographic jobs can retain the capture independently of any optional cache.
pub struct LoadedCapture {
    raw: Arc<Capture>,
    proxy: Mutex<Sampling>,
    file: FileKey,
}

type Sample = BoxFuture<'static, Result<Arc<CaptureProxy>>>;

/// Neither a pending worker nor a completed proxy keeps itself in the cache.
#[derive(Default)]
enum Sampling {
    #[default]
    Idle,
    Running(WeakShared<Sample>),
    Ready(Weak<CaptureProxy>),
}

impl LoadedCapture {
    pub fn open(path: &Path) -> Result<Arc<Self>> {
        let file = FileKey::new(path);
        let pixels = capture::decode(file.path())?;
        CaptureInfo::for_registration(pixels.header())?;
        Ok(Self::new(file, pixels))
    }

    pub(crate) fn from_inspection(key: &CaptureKey, capture: Capture) -> Result<Arc<Self>> {
        if &CaptureInfo::for_registration(capture.header())? != key.info() {
            return Err(Error::Acquisition(
                "decoded RAW differs from its inspected header".into(),
            ));
        }
        Ok(Self::new(key.file().clone(), capture))
    }

    fn new(file: FileKey, capture: Capture) -> Arc<Self> {
        Arc::new(Self {
            file,
            raw: Arc::new(capture),
            proxy: Mutex::default(),
        })
    }

    pub fn file(&self) -> &FileKey {
        &self.file
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    pub fn raw(&self) -> &Arc<Capture> {
        &self.raw
    }

    pub fn capture_flip(&self) -> Result<i32> {
        Ok(self.raw.header().capture_flip()?)
    }

    pub fn info(&self) -> CaptureInfo {
        CaptureInfo::from(self.raw.header())
    }

    pub fn camera_model(&self) -> String {
        let header = self.raw.header();
        format!("{} {}", header.make, header.model)
            .trim()
            .to_owned()
    }

    pub fn area(&self) -> Rect {
        self.raw.header().developed_area()
    }

    pub fn validate_area(&self, area: Rect) -> Result<()> {
        if !self.area().contains_region(area) {
            return Err(Error::InvalidParameter(
                "view region is outside the photographic frame",
            ));
        }
        Ok(())
    }

    pub fn retained_bytes(&self) -> u64 {
        self.raw.retained_bytes() + (size_of::<Self>() + self.file.retained_path_bytes()) as u64
    }

    /// Only consumers retain the shared wait. Leaving the last wait requests
    /// cancellation without revoking the worker's capture or a later retry.
    pub(crate) async fn camera_proxy(
        self: &Arc<Self>,
        sample: impl FnOnce(Arc<Self>, &dyn Fn() -> bool) -> Result<CaptureProxy> + Send + 'static,
    ) -> Result<Arc<CaptureProxy>> {
        let flight = {
            let mut state = self.proxy.lock().unwrap();
            let running = match &*state {
                Sampling::Running(wait) => wait.upgrade(),
                Sampling::Ready(proxy) => {
                    if let Some(proxy) = proxy.upgrade() {
                        return Ok(proxy);
                    }
                    None
                }
                Sampling::Idle => None,
            };
            running.unwrap_or_else(|| {
                let flight = self.clone().sample(sample).boxed().shared();
                *state = Sampling::Running(flight.downgrade().expect("new sampling job"));
                flight
            })
        };
        flight.await
    }

    async fn sample(
        self: Arc<Self>,
        sample: impl FnOnce(Arc<Self>, &dyn Fn() -> bool) -> Result<CaptureProxy> + Send + 'static,
    ) -> Result<Arc<CaptureProxy>> {
        let demand = Arc::new(());
        let signal = Arc::downgrade(&demand);
        let capture = self.clone();
        let result = crate::run_blocking(move || {
            let stopped = || signal.strong_count() == 0;
            if stopped() {
                return Err(Error::Unavailable("camera preview demand retired"));
            }
            let pixels = sample(capture.clone(), &stopped)?;
            if pixels.identity() != Some(&capture.identity()) {
                return Err(Error::Acquisition(
                    "sampled proxy differs from its capture".into(),
                ));
            }
            Ok(Arc::new(pixels))
        })
        .await
        .unwrap_or(Err(Error::Unavailable("camera preview sampling panicked")));
        drop(demand);
        *self.proxy.lock().unwrap() = match &result {
            Ok(pixels) => Sampling::Ready(Arc::downgrade(pixels)),
            Err(_) => Sampling::Idle,
        };
        result
    }
}

/// Signed binary16 camera RGB at nominal white 1, before photographic correction or grading.
#[derive(Clone)]
pub struct CaptureProxy {
    origin: Origin,
    width: u32,
    height: u32,
    pixels: Arc<Vec<[u16; 3]>>,
    matrix: DMat3,
}

#[derive(Clone)]
enum Origin {
    Sampled(CameraIdentity),
    Restored { file: FileKey, area: [u32; 4] },
    Synthetic,
}

/// Compare proxy storage without keeping the samples alive. Independently
/// restored proxies get independent storage even when they describe one file.
#[derive(Clone)]
pub struct ProxyStorageIdentity {
    pixels: Weak<Vec<[u16; 3]>>,
    file: Option<crate::FileKey>,
}

impl PartialEq for ProxyStorageIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.pixels.ptr_eq(&other.pixels)
    }
}

impl ProxyStorageIdentity {
    pub fn file(&self) -> Option<&FileKey> {
        self.file.as_ref()
    }
}

impl CaptureProxy {
    pub const MAX_EDGE: u32 = 512;

    fn encode([r, g, b, _]: [f32; 4]) -> Result<[u16; 3]> {
        let rgb = [r, g, b];
        if !rgb.iter().all(|v| v.abs() <= crate::MAX_SOURCE_GAIN as f32) {
            return Err(Error::InvalidParameter(
                "camera proxy sample outside the supported range",
            ));
        }
        Ok(rgb.map(|v| half::f16::from_f32(v).to_bits()))
    }

    pub fn camera_to_ap1(&self) -> DMat3 {
        self.matrix
    }

    /// Dimensions of the camera-light proxy, without decoding the capture.
    pub fn dimensions_for(area: Rect) -> Result<[u32; 2]> {
        area.validate()?;
        let scale = (f64::from(Self::MAX_EDGE) / f64::from(area.width.max(area.height))).min(1.0);
        Ok([area.width, area.height].map(|n| (f64::from(n) * scale).round().max(1.0) as u32))
    }

    /// Construct a display proxy from normalized camera light.
    pub fn from_cached(
        [width, height]: [u32; 2],
        pixels: Vec<[f32; 4]>,
        matrix: DMat3,
    ) -> Result<Self> {
        Self::from_encoded(
            [width, height],
            pixels
                .into_iter()
                .map(Self::encode)
                .collect::<Result<_>>()?,
            matrix,
        )
    }

    fn from_encoded(
        [width, height]: [u32; 2],
        pixels: Vec<[u16; 3]>,
        matrix: DMat3,
    ) -> Result<Self> {
        if width == 0
            || height == 0
            || width > Self::MAX_EDGE
            || height > Self::MAX_EDGE
            || pixels.len() != (width * height) as usize
            || !matrix.is_finite()
        {
            return Err(Error::InvalidParameter("invalid cached camera proxy"));
        }
        Ok(Self {
            origin: Origin::Synthetic,
            width,
            height,
            pixels: Arc::new(pixels),
            matrix,
        })
    }

    /// Restore cache data whose capture identity and sample payload have already been verified.
    pub fn from_verified_cache(
        file: FileKey,
        info: &CaptureInfo,
        pixels: Vec<[u16; 3]>,
    ) -> Result<Self> {
        // Binary16 magnitudes sort in numeric order, with infinities and NaNs
        // above the supported range. The sign bit carries below-black light.
        let maximum = half::f16::from_f32(crate::MAX_SOURCE_GAIN as f32).to_bits();
        if pixels.iter().flatten().any(|bits| bits & 0x7fff > maximum) {
            return Err(Error::InvalidParameter(
                "cached camera proxy sample outside the supported range",
            ));
        }
        let size = Self::dimensions_for(info.area.into())?;
        let mut proxy = Self::from_encoded(size, pixels, info.transforms.unity)?;
        proxy.origin = Origin::Restored {
            file,
            area: info.area,
        };
        Ok(proxy)
    }

    /// Packed RGB16F in the same representation as the disposable disk cache.
    pub fn encoded(&self) -> &[[u16; 3]] {
        &self.pixels
    }

    /// Expand to the normalized camera-light layout used for processing.
    pub fn expand(&self) -> Vec<[f32; 4]> {
        self.pixels
            .iter()
            .map(|pixel| {
                let [r, g, b] = pixel.map(|bits| half::f16::from_bits(bits).to_f32());
                [r, g, b, 0.]
            })
            .collect()
    }

    pub fn from_samples(capture: &LoadedCapture, pixels: Vec<[f32; 4]>) -> Result<Self> {
        let dimensions = Self::dimensions_for(capture.area())?;
        let mut proxy = Self::from_cached(dimensions, pixels, capture.info().transforms.unity)?;
        proxy.origin = Origin::Sampled(capture.identity());
        Ok(proxy)
    }

    /// A reduced raster cannot reveal the original frame's extent or offset.
    pub fn matches_provenance(&self, file: &crate::FileKey, info: &CaptureInfo) -> bool {
        match &self.origin {
            Origin::Sampled(identity) => identity.file() == file && identity.matches_info(info),
            Origin::Restored { file: cached, area } => {
                cached == file && *area == info.area && self.matrix == info.transforms.unity
            }
            Origin::Synthetic => self.matrix == info.transforms.unity,
        }
    }

    pub fn identity(&self) -> Option<&CameraIdentity> {
        match &self.origin {
            Origin::Sampled(identity) => Some(identity),
            _ => None,
        }
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn storage_identity(&self) -> ProxyStorageIdentity {
        ProxyStorageIdentity {
            pixels: Arc::downgrade(&self.pixels),
            file: match &self.origin {
                Origin::Restored { file, .. } => Some(file.clone()),
                _ => None,
            },
        }
    }

    pub fn retained_bytes(&self) -> u64 {
        (self.pixels.capacity() * size_of::<[u16; 3]>()
            + size_of::<Self>()
            + size_of::<Vec<[u16; 3]>>()) as u64
            + match &self.origin {
                Origin::Sampled(identity) => identity.heap_bytes(),
                Origin::Restored { file, .. } => file.retained_path_bytes() as u64,
                Origin::Synthetic => 0,
            }
    }
}

#[cfg(test)]
pub(crate) fn fixture_proxy(capture: Arc<LoadedCapture>) -> Result<CaptureProxy> {
    let [width, height] = CaptureProxy::dimensions_for(capture.area())?;
    CaptureProxy::from_samples(
        &capture,
        vec![[0.25, 0.5, 1., 0.]; (width * height) as usize],
    )
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod proxy_tests;
