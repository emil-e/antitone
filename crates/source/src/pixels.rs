use crate::{
    Error, SampleGrid,
    raw::{Developed, FrozenRaw, Metadata, RawFile, Rect},
};
use glam::{DMat3, DVec3};
use std::{
    path::Path,
    sync::{Arc, Mutex, Weak},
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
    proxy: Arc<Mutex<Weak<CameraPixels>>>,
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
            proxy: Default::default(),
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

    /// Join concurrent sampling of this development without retaining the result.
    /// Call on a worker: the first caller samples while others wait for its pixels.
    pub fn camera_proxy(&self) -> Result<Arc<CameraPixels>> {
        let mut current = self.proxy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pixels) = current.upgrade() {
            return Ok(pixels);
        }
        let pixels = Arc::new(CameraPixels::from_source(self)?);
        *current = Arc::downgrade(&pixels);
        Ok(pixels)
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

/// Sparse access to a regular grid of averages without constructing the raster.
pub struct CameraGrid<'a> {
    image: Developed<'a>,
    raster: SampleGrid,
    samples: [u32; 2],
}

impl DevelopedSource {
    pub fn camera_grid(&self, size: [u32; 2], max_samples_per_axis: u32) -> Result<CameraGrid<'_>> {
        let area = self.area();
        let [width, height] = size;
        if width == 0
            || height == 0
            || max_samples_per_axis == 0
            || width > area.width
            || height > area.height
        {
            return Err(Error::InvalidParameter("invalid camera sampling grid"));
        }
        let samples = [
            (area.width / width).min(max_samples_per_axis),
            (area.height / height).min(max_samples_per_axis),
        ];
        Ok(CameraGrid {
            image: self.camera_image()?,
            raster: SampleGrid::new(area, [width * samples[0], height * samples[1]])?,
            samples,
        })
    }
}

impl CameraGrid<'_> {
    pub fn sample(&self, [x, y]: [u32; 2]) -> Result<[f32; 4]> {
        let [nx, ny] = self.samples;
        let [width, height] = self.raster.size();
        if x >= width / nx || y >= height / ny {
            return Err(Error::InvalidParameter("sample outside camera grid"));
        }
        let mut sum = [0f64; 3];
        for sy in 0..ny {
            for sx in 0..nx {
                let [px, py] = self.raster.source_pixel([x * nx + sx, y * ny + sy])?;
                let sample = self.image.pixel_samples(px, py)?;
                for c in 0..3 {
                    sum[c] += f64::from(sample[c]);
                }
            }
        }
        let count = f64::from(nx) * f64::from(ny);
        let [r, g, b] = sum.map(|v| (v / count) as f32);
        Ok([r, g, b, 0.])
    }
}

/// Camera RGB shared by cards and the provisional canvas before correction or rendering.
/// Store binary16 bits relative to 2¹⁶ camera codes: a power-of-two scale keeps
/// nominal white near one and leaves room for highlight and shading gains.
#[derive(Clone)]
pub struct CameraPixels {
    identity: Option<CameraIdentity>,
    cached_file: Option<crate::FileKey>,
    width: u32,
    height: u32,
    pixels: Arc<Vec<[u16; 3]>>,
    matrix: DMat3,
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
    pub fn file(&self) -> Option<&Path> {
        self.file.as_ref().map(crate::FileKey::path)
    }
}

impl CameraPixels {
    pub const MAX_EDGE: u32 = 512;
    const SCALE: f32 = 65536.;

    fn encode([r, g, b, _]: [f32; 4]) -> [u16; 3] {
        [r, g, b].map(|v| half::f16::from_f32(v / Self::SCALE).to_bits())
    }

    pub fn camera_to_ap1(&self) -> DMat3 {
        self.matrix
    }

    /// Increment when the sampling grid or filter changes.
    pub const SAMPLING_VERSION: u32 = 2;

    /// The raster produced by `from_source`, without loading the RAW.
    pub fn dimensions_for(area: Rect) -> Result<[u32; 2]> {
        preview_dimensions(area, Self::MAX_EDGE).map(Into::into)
    }

    /// Construct a display proxy from continuous camera codes.
    pub fn from_cached(
        [width, height]: [u32; 2],
        pixels: Vec<[f32; 4]>,
        matrix: DMat3,
    ) -> Result<Self> {
        Self::from_encoded(
            [width, height],
            pixels.into_iter().map(Self::encode).collect(),
            matrix,
        )
    }

    fn from_encoded(
        [width, height]: [u32; 2],
        pixels: Vec<[u16; 3]>,
        matrix: DMat3,
    ) -> Result<Self> {
        // Nonnegative binary16 bit patterns sort in numeric order, with infinities,
        // NaNs and negative encodings above the largest supported camera value.
        let maximum = half::f16::from_f32(crate::MAX_CAMERA_SOURCE_CODE / Self::SCALE).to_bits();
        if width == 0
            || height == 0
            || width > Self::MAX_EDGE
            || height > Self::MAX_EDGE
            || pixels.len() != (width * height) as usize
            || !matrix.is_finite()
            || pixels.iter().flatten().any(|&bits| bits > maximum)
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
        pixels: Vec<[u16; 3]>,
        matrix: DMat3,
    ) -> Result<Self> {
        let mut proxy = Self::from_encoded(size, pixels, matrix)?;
        proxy.cached_file = Some(file);
        Ok(proxy)
    }

    /// Packed RGB16F in the same representation as the disposable disk cache.
    pub fn encoded(&self) -> &[[u16; 3]] {
        &self.pixels
    }

    /// Expand to the continuous camera-code layout used for processing.
    pub fn expand(&self) -> Vec<[f32; 4]> {
        self.pixels
            .iter()
            .map(|pixel| {
                let [r, g, b] = pixel.map(|bits| half::f16::from_bits(bits).to_f32() * Self::SCALE);
                [r, g, b, 0.]
            })
            .collect()
    }

    pub fn from_source(source: &DevelopedSource) -> Result<Self> {
        Self::sample(source, Self::MAX_EDGE)
    }

    fn sample(source: &DevelopedSource, maximum: u32) -> Result<Self> {
        let area = source.area();
        let (width, height) = preview_dimensions(area, maximum)?;
        let grid = source.camera_grid([width, height], 2)?;
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            for x in 0..width {
                pixels.push(Self::encode(grid.sample([x, y])?));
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
        (self.pixels.capacity() * size_of::<[u16; 3]>()
            + size_of::<Self>()
            + size_of::<Vec<[u16; 3]>>()) as u64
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
