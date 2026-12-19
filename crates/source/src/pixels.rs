use crate::{
    Error, SampleGrid,
    raw::{Developed, FrozenRaw, Metadata, RawFile, Rect},
};
use glam::{DMat3, DVec3};
use std::{
    path::Path,
    sync::{Arc, Weak},
};

#[path = "camera_identity.rs"]
mod camera_identity;
pub use camera_identity::CameraIdentity;

type Result<T> = std::result::Result<T, Error>;

/// Immutable native pixels and development facts shared by camera-source consumers.
///
/// Neither the native owner nor mutation APIs are exposed:
/// ```compile_fail
/// use antitone_source::DevelopedSource;
/// fn redevelop(source: &mut DevelopedSource) {
///     source.raw.develop_camera([1.0; 4]);
/// }
/// ```
/// Image borrows cannot outlive their source lease:
/// ```compile_fail
/// use std::sync::Arc;
/// use antitone_source::DevelopedSource;
/// fn release_while_reading(source: Arc<DevelopedSource>) {
///     let image = source.camera_image().unwrap();
///     drop(source);
///     image.pixel_codes(0, 0).unwrap();
/// }
/// ```
#[derive(Clone)]
pub struct DevelopedSource {
    raw: Arc<FrozenRaw>,
    file: crate::FileKey,
    camera_to_ap1: DMat3,
    camera_model: String,
    area: Rect,
    white_balance: [f64; 4],
    source_scale: f64,
}

impl DevelopedSource {
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn open_fixture(path: &Path, wb: Option<[f64; 4]>) -> Result<Arc<Self>> {
        Self::from_fixture(RawFile::open_with_wb(path, wb)?, wb).map(Arc::new)
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn from_fixture(mut raw: RawFile, wb: Option<[f64; 4]>) -> Result<Self> {
        raw.set_bayer(crate::raw::demosaic::Bayer::fixture());
        Self::from_raw(raw, wb)
    }

    /// Without a supplied device this supports non-Bayer and SDK sources.
    /// For standard Bayer pixels configure the handle before calling `from_raw`.
    pub fn open(path: &Path, white_balance: Option<[f64; 4]>) -> Result<Arc<Self>> {
        Self::open_with_priority(
            path,
            white_balance,
            crate::raw::DevelopmentPriority::Foreground,
        )
    }

    pub fn open_with_priority(
        path: &Path,
        white_balance: Option<[f64; 4]>,
        priority: crate::raw::DevelopmentPriority,
    ) -> Result<Arc<Self>> {
        let mut raw = RawFile::open_with_wb(path, white_balance)?;
        raw.set_development_priority(priority);
        Self::from_raw(raw, white_balance).map(Arc::new)
    }

    /// Develop and freeze a caller-configured, uniquely owned RAW handle.
    pub fn from_raw(mut raw: RawFile, white_balance: Option<[f64; 4]>) -> Result<Self> {
        let wb = white_balance.unwrap_or_else(|| raw.metadata().as_shot_wb());
        raw.develop_camera(wb)?;

        // The SDK supplies the basis of the developed pixels with the result.
        let metadata = raw.metadata();
        let matrix = metadata.camera_to_ap1()?;
        let camera_model = metadata.camera_model();
        let (_, area) = raw.source_layout()?;
        let wb = raw.white_balance(wb);
        let source_scale = metadata.source_scale(wb)?;
        Ok(Self {
            file: raw.file.clone(),
            raw: Arc::new(raw.freeze()?),
            camera_to_ap1: matrix,
            camera_model,
            area,
            white_balance: wb,
            source_scale,
        })
    }

    /// Explicit native allocations plus this Rust payload/string capacity, charged once.
    /// Excludes SDK-private/stdlib heap, Arc/store bookkeeping and allocator-held VM;
    /// this is not total native heap or process footprint. None disables cache admission.
    pub fn retained_bytes(&self) -> Option<u64> {
        let bytes = self
            .raw
            .retained_bytes()?
            .checked_add(size_of::<Self>() as u64)?
            .checked_add(size_of::<FrozenRaw>() as u64)?
            .checked_add(self.camera_model.capacity() as u64)?;
        let bytes = bytes.checked_add(self.file.path.capacity() as u64)?;
        Some(bytes)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.file.path
    }

    pub fn metadata(&self) -> Metadata {
        self.raw.metadata().into()
    }

    pub fn demosaic_backend(&self) -> crate::raw::DemosaicBackend {
        self.raw.demosaic_backend()
    }

    /// Recorded colour basis; positive image production uses `positive_matrix`.
    pub fn camera_to_ap1(&self) -> DMat3 {
        self.camera_to_ap1
    }

    pub fn camera_model(&self) -> &str {
        &self.camera_model
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    pub fn white_balance(&self) -> [f64; 4] {
        self.white_balance
    }

    pub fn validate_area(&self, area: Rect) -> Result<()> {
        if !self.area.contains_region(area) {
            return Err(Error::InvalidParameter(
                "view region is outside the active source area",
            ));
        }
        Ok(())
    }

    /// Source camera light, with LibRaw's WB-normalization scale already restored.
    pub fn camera_image(&self) -> Result<Developed<'_>> {
        Ok(self
            .raw
            .camera_image()?
            .with_source_scale(self.source_scale)?)
    }

    pub fn dimensions(&self) -> Result<(u32, u32)> {
        let image = self.camera_image()?;
        Ok((image.width, image.height))
    }

    pub fn pixel(&self, x: u32, y: u32) -> Result<DVec3> {
        Ok(self.camera_image()?.pixel(x, y)?)
    }

    pub fn preview_dimensions(&self, maximum: u32) -> Result<(u32, u32)> {
        preview_dimensions(self.area, maximum)
    }

    /// Unconverted camera samples in code units at display-grid centres; no requantization.
    pub fn preview_source(&self, maximum: u32) -> Result<(u32, u32, Vec<[f32; 4]>)> {
        self.preview_source_in(self.area(), maximum)
    }

    fn preview_source_in(&self, area: Rect, maximum: u32) -> Result<(u32, u32, Vec<[f32; 4]>)> {
        let (width, height) = preview_dimensions(area, maximum)?;
        let image = self.camera_image()?;
        let raster = SampleGrid::new(area, [width, height])?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                let [sx, sy] = raster.source_pixel([x, y])?;
                pixels.push(image.pixel_samples(sx, sy)?);
            }
        }
        Ok((width, height, pixels))
    }
}

/// Developed camera-RGB thumbnail data before measured illumination correction or rendering.
/// The production proxy has a 256-pixel maximum edge, without upscaling.
#[derive(Clone)]
pub struct CameraPixels {
    identity: Option<CameraIdentity>,
    cached_file: Option<crate::FileKey>,
    width: u32,
    height: u32,
    pixels: Arc<Vec<[f32; 4]>>,
    // Physical colour basis retained for estimator sampling and source inspection.
    matrix: DMat3,
}

/// Compare proxy storage without keeping the samples alive. Independently
/// restored proxies get independent storage even when they describe one file.
#[derive(Clone)]
pub struct ProxyStorageIdentity {
    pixels: Weak<Vec<[f32; 4]>>,
    file: Option<crate::FileKey>,
}

impl PartialEq for ProxyStorageIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.pixels.ptr_eq(&other.pixels)
    }
}

impl ProxyStorageIdentity {
    pub fn file(&self) -> Option<&Path> {
        self.file.as_ref().map(crate::FileKey::path)
    }
}

impl CameraPixels {
    pub const MAX_EDGE: u32 = 256;

    pub fn camera_to_ap1(&self) -> DMat3 {
        self.matrix
    }

    /// Increment when the sampling grid or filter changes.
    pub const SAMPLING_VERSION: u32 = 1;

    /// The raster produced by `from_source`, without loading the RAW.
    pub fn dimensions_for(area: Rect) -> Result<[u32; 2]> {
        preview_dimensions(area, Self::MAX_EDGE).map(Into::into)
    }

    /// Restore camera samples from a disposable cache that already verified the capture identity.
    pub fn from_cached(
        [width, height]: [u32; 2],
        pixels: Vec<[f32; 4]>,
        matrix: DMat3,
    ) -> Result<Self> {
        if width == 0
            || height == 0
            || width > Self::MAX_EDGE
            || height > Self::MAX_EDGE
            || pixels.len() != (width * height) as usize
            || !matrix.is_finite()
            || pixels
                .iter()
                .flatten()
                .any(|value| !(0. ..=crate::MAX_CAMERA_SOURCE_CODE).contains(value))
        {
            return Err(Error::InvalidParameter("invalid cached camera proxy"));
        }
        Ok(Self {
            identity: None,
            cached_file: None,
            width,
            height,
            pixels: Arc::new(pixels),
            matrix,
        })
    }

    /// Restore cache data whose source identity and sample payload have already been verified.
    pub fn from_verified_cache(
        file: crate::FileKey,
        size: [u32; 2],
        pixels: Vec<[f32; 4]>,
        matrix: DMat3,
    ) -> Result<Self> {
        let mut proxy = Self::from_cached(size, pixels, matrix)?;
        proxy.cached_file = Some(file);
        Ok(proxy)
    }

    pub fn pixels(&self) -> &[[f32; 4]] {
        &self.pixels
    }

    pub fn from_source(source: &DevelopedSource) -> Result<Self> {
        Self::sample(source, Self::MAX_EDGE)
    }

    fn sample(source: &DevelopedSource, maximum: u32) -> Result<Self> {
        let area = source.area();
        let (width, height) = preview_dimensions(area, maximum)?;
        let image = source.camera_image()?;
        // A bounded stratified grid reduces grain/aliasing without reading every
        // original in each proxy footprint. Measurements use their own source sampling.
        let samples = [
            (area.width / width).clamp(1, 4),
            (area.height / height).clamp(1, 4),
        ];
        let raster = SampleGrid::new(area, [width * samples[0], height * samples[1]])?;
        let count = f64::from(samples[0] * samples[1]);
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0f64; 3];
                for sy in 0..samples[1] {
                    for sx in 0..samples[0] {
                        let [px, py] =
                            raster.source_pixel([x * samples[0] + sx, y * samples[1] + sy])?;
                        let sample = image.pixel_samples(px, py)?;
                        for c in 0..3 {
                            sum[c] += f64::from(sample[c]);
                        }
                    }
                }
                pixels.push([
                    (sum[0] / count) as f32,
                    (sum[1] / count) as f32,
                    (sum[2] / count) as f32,
                    0.,
                ]);
            }
        }
        Ok(Self {
            identity: Some(source.identity()),
            cached_file: None,
            width,
            height,
            pixels: Arc::new(pixels),
            matrix: source.camera_to_ap1(),
        })
    }

    /// Match any known file and native development facts. A restored proxy's
    /// cache key has already established its development.
    pub fn matches_provenance(
        &self,
        file: &crate::FileKey,
        development: &crate::Development,
    ) -> bool {
        self.identity.as_ref().is_none_or(|identity| {
            identity.file() == file.path() && identity.matches_development(development)
        }) && self
            .cached_file
            .as_ref()
            .is_none_or(|cached| cached == file)
    }

    pub fn identity(&self) -> Option<&CameraIdentity> {
        self.identity.as_ref()
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn storage_identity(&self) -> ProxyStorageIdentity {
        ProxyStorageIdentity {
            pixels: Arc::downgrade(&self.pixels),
            file: self.cached_file.clone(),
        }
    }

    pub fn retained_bytes(&self) -> u64 {
        (self.pixels.capacity() * size_of::<[f32; 4]>()
            + size_of::<Self>()
            + size_of::<Vec<[f32; 4]>>()) as u64
            + self.identity.as_ref().map_or(0, CameraIdentity::heap_bytes)
    }
}

#[cfg(test)]
#[path = "proxy_tests.rs"]
mod proxy_tests;
#[cfg(test)]
#[path = "source_scale_tests.rs"]
mod source_scale_tests;

fn preview_dimensions(area: Rect, maximum: u32) -> Result<(u32, u32)> {
    if maximum == 0 {
        return Err(Error::InvalidParameter("preview size must be positive"));
    }
    let scale = (f64::from(maximum) / f64::from(area.width.max(area.height))).min(1.0);
    let width = (f64::from(area.width) * scale).round().max(1.0) as u32;
    let height = (f64::from(area.height) * scale).round().max(1.0) as u32;
    Ok((width, height))
}
