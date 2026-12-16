use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::marker::PhantomData;
use std::path::Path;
use std::ptr::NonNull;

use glam::{DMat3, DVec3};

use crate::Error;
pub use crate::Rect;
use crate::lens::EmbeddedLensGeometry;

mod nikon;
mod optics;
mod panasonic;
mod sony;
use optics::EmbeddedOptics;
pub use sony::{SonyLensData, SonyLensDataStatus};
#[cfg(feature = "gpu")]
pub mod demosaic;
mod lens_source;
#[cfg(test)]
use crate::{panasonic_fixture, raw_fixture as fixture, sony_fixture};

#[derive(Debug, Clone, Copy)]
pub enum CameraBasis {
    LinearSrgb(DMat3),
    XyzD50 {
        camera: DMat3,
        daylight: DMat3,
        as_shot: DMat3,
    },
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMetadata {
    make: [c_char; 64],
    model: [c_char; 64],
    decoder: [c_char; 128],
    pub width: u32,
    pub height: u32,
    pub raw_width: u32,
    pub raw_height: u32,
    pub left_margin: u32,
    pub top_margin: u32,
    pub inset_left: u32,
    pub inset_top: u32,
    pub inset_width: u32,
    pub inset_height: u32,
    pub flip: i32,
    pub colors: u32,
    pub filters: u32,
    pub raw_bps: u32,
    pub black: u32,
    pub maximum: u32,
    pub cblack: [u32; 4],
    pub linear_max: [u32; 4],
    pub cam_mul: [f64; 4],
    pub daylight_mul: [f64; 4],
    rgb_cam: [f64; 9],
    lens_disabled: u32,
    as_shot_wb_applied: u32,
    capture_time: [u8; 20],
}

/// The selected developer's header and camera basis, independent of pixel storage.
#[derive(Debug, Clone, Copy)]
pub struct Metadata {
    native: NativeMetadata,
    optics: Option<EmbeddedOptics>,
    #[cfg(feature = "dng-sdk")]
    sdk: Option<antitone_dng_sdk::Header>,
}

impl std::ops::Deref for Metadata {
    type Target = NativeMetadata;
    fn deref(&self) -> &Self::Target {
        &self.native
    }
}
impl std::ops::DerefMut for Metadata {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.native
    }
}

impl Metadata {
    fn from_native(native: NativeMetadata) -> Self {
        Self {
            native,
            optics: None,
            #[cfg(feature = "dng-sdk")]
            sdk: None,
        }
    }

    #[cfg(feature = "dng-sdk")]
    fn from_dng(header: antitone_dng_sdk::Header) -> Result<Self, Error> {
        let capture = header.capture;
        let [width, height] = header.dimensions;
        let [raw_width, raw_height] = header.original_dimensions;
        let [left, top] = header.active_origin;
        let [x, y, inset_width, inset_height] = header.default_crop;
        let [r, g, b] = header.as_shot_wb;
        // The shared metadata layout repeats four two-bit CFA indices across eight rows.
        let [a, green, c, d] = capture.cfa.map(u32::from);
        let filters = (a | green << 2 | c << 4 | d << 6) * 0x01010101;
        Ok(Self {
            native: NativeMetadata {
                make: capture.make,
                model: capture.model,
                decoder: [0; 128],
                width,
                height,
                raw_width,
                raw_height,
                left_margin: left,
                top_margin: top,
                inset_left: left + x,
                inset_top: top + y,
                inset_width,
                inset_height,
                flip: libraw_flip_from_tiff(header.orientation)?,
                colors: 3,
                filters,
                raw_bps: capture.bits_per_sample,
                black: capture.black as u32,
                maximum: capture.white as u32,
                cblack: [0; 4],
                linear_max: [0; 4],
                cam_mul: [r, g, b, 0.],
                daylight_mul: [0.; 4],
                rgb_cam: [0.; 9],
                lens_disabled: 0,
                as_shot_wb_applied: 0,
                capture_time: capture.capture_time,
            },
            optics: None,
            sdk: Some(header),
        })
    }

    /// The direct-SDK route, whose transactions the bridge serializes process-wide.
    pub fn uses_sdk(&self) -> bool {
        #[cfg(feature = "dng-sdk")]
        {
            self.sdk.is_some()
        }
        #[cfg(not(feature = "dng-sdk"))]
        {
            false
        }
    }

    /// Uninterpreted EXIF original-capture timestamp.
    pub fn capture_time_bytes(&self) -> &[u8; 19] {
        self.native
            .capture_time
            .first_chunk()
            .expect("fixed EXIF timestamp storage")
    }

    pub(crate) fn pre_applied_wb(&self) -> Option<[f64; 3]> {
        (!self.uses_sdk() && self.as_shot_wb_applied != 0)
            .then(|| [self.cam_mul[0], self.cam_mul[1], self.cam_mul[2]])
    }

    pub fn make(&self) -> String {
        ffi_string(&self.make)
    }

    pub fn model(&self) -> String {
        ffi_string(&self.model)
    }

    pub fn decoder(&self) -> String {
        #[cfg(feature = "dng-sdk")]
        if self.sdk.is_some() {
            return antitone_dng_sdk::INTERPRETATION.into();
        }
        ffi_string(&self.decoder)
    }

    /// Colour basis of the decoder's camera RGB, before choosing a working space.
    pub fn camera_basis(&self) -> CameraBasis {
        #[cfg(feature = "dng-sdk")]
        if let Some(header) = self.sdk {
            return CameraBasis::XyzD50 {
                camera: header.camera_to_xyz_d50,
                daylight: header.daylight_to_xyz_d50,
                as_shot: header.as_shot_to_xyz_d50,
            };
        }
        CameraBasis::LinearSrgb(DMat3::from_cols_array(&self.rgb_cam))
    }

    pub fn camera_model(&self) -> String {
        let make = self.make();
        if make.is_empty() {
            self.model()
        } else {
            format!("{make} {}", self.model())
        }
    }

    /// Selects as-shot gains, sharing green with an unspecified second green on three-color sources.
    /// Raw metadata and explicitly supplied development gains remain unchanged.
    pub fn as_shot_wb(&self) -> [f64; 4] {
        #[cfg(feature = "dng-sdk")]
        if let Some(header) = self.sdk {
            let [r, g, b] = header.as_shot_wb;
            return [r, g, b, g];
        }
        let mut wb = self.cam_mul;
        if self.colors == 3 && wb[3] == 0. {
            wb[3] = wb[1];
        }
        wb
    }

    pub fn lens_geometry(&self) -> Result<Option<EmbeddedLensGeometry>, Error> {
        Ok(self.embedded_lens()?.map(|(geometry, _)| geometry))
    }

    /// Sony's selected lens tables and component status, including when development bypasses optics.
    pub fn sony_lens_data(&self) -> Option<&SonyLensData> {
        match &self.optics {
            Some(EmbeddedOptics::Sony(lens)) => Some(lens),
            _ => None,
        }
    }

    fn embedded_lens(&self) -> Result<Option<(EmbeddedLensGeometry, &'static [u8])>, Error> {
        if self.uses_sdk() || self.lens_disabled != 0 {
            return Ok(None);
        }
        let sony = match &self.optics {
            Some(EmbeddedOptics::Nikon(nikon)) => return nikon.geometry(self),
            Some(EmbeddedOptics::Panasonic(panasonic)) => {
                return Ok(Some((
                    panasonic.geometry(self)?,
                    b"panasonic-full-sensor-distortion-v1",
                )));
            }
            Some(EmbeddedOptics::Sony(sony)) => sony,
            None => return Ok(None),
        };
        let Some(profile) = sony.profile()? else {
            return Ok(None);
        };
        if !profile.has_distortion() && !profile.has_ca() && !profile.has_vignetting() {
            return Ok(None);
        }
        let geometry = EmbeddedLensGeometry::new(profile, self.native_image_area()?)?;
        Ok(Some((
            geometry,
            b"sony-active-shading-before-bilinear-valid-rectangle-v2",
        )))
    }

    pub fn source_scale(&self, white_balance: [f64; 4]) -> Result<f64, Error> {
        if self.uses_sdk() {
            Ok(1.)
        } else {
            let effective = libraw_effective_wb(white_balance, self.pre_applied_wb())?;
            libraw_green_scale(effective)
        }
    }

    pub fn source_dimensions(&self) -> Result<[u32; 2], Error> {
        Ok(self
            .lens_geometry()?
            .map_or([self.width, self.height], |g| g.size()))
    }

    pub fn lens_correction_enabled(&self) -> bool {
        self.lens_disabled == 0
    }

    pub fn lens_identity(&self) -> Result<Option<String>, Error> {
        Ok(self
            .embedded_lens()?
            .map(|(geometry, algorithm)| geometry.identity(algorithm)))
    }

    pub fn capture_flip(&self) -> Result<i32, Error> {
        Ok(self.flip)
    }

    pub fn image_area(&self) -> Result<Rect, Error> {
        if let Some(geometry) = self.lens_geometry()? {
            let [width, height] = geometry.size();
            return Ok(Rect {
                x: 0,
                y: 0,
                width,
                height,
            });
        }
        self.native_image_area()
    }

    pub fn native_image_area(&self) -> Result<Rect, Error> {
        // LibRaw can report crop dimensions with 0xffff for an unknown origin.
        // Without a position, retain its decoded raster rather than inventing a crop.
        let unknown_origin = !self.uses_sdk()
            && (self.inset_left == u32::from(u16::MAX) || self.inset_top == u32::from(u16::MAX));
        if unknown_origin || (self.inset_width == 0 && self.inset_height == 0) {
            return Ok(Rect {
                x: 0,
                y: 0,
                width: self.width,
                height: self.height,
            });
        }
        let x = self.inset_left.checked_sub(self.left_margin);
        let y = self.inset_top.checked_sub(self.top_margin);
        match (x, y) {
            (Some(x), Some(y))
                if self.inset_width > 0
                    && self.inset_height > 0
                    && x.checked_add(self.inset_width)
                        .is_some_and(|v| v <= self.width)
                    && y.checked_add(self.inset_height)
                        .is_some_and(|v| v <= self.height) =>
            {
                Ok(Rect {
                    x,
                    y,
                    width: self.inset_width,
                    height: self.inset_height,
                })
            }
            _ => Err(Error::Raw("invalid metadata-defined image inset".into())),
        }
    }
}

/// Gains entering LibRaw's normalization after undoing any capture-time balance.
fn libraw_effective_wb(
    requested: [f64; 4],
    pre_applied: Option<[f64; 3]>,
) -> Result<[f64; 4], Error> {
    let mut gains = requested.map(|value| value as f32);
    if let Some(applied) = pre_applied {
        for c in 0..3 {
            let applied = applied[c] as f32;
            if !applied.is_finite() || applied <= 0.00001 {
                return Err(Error::InvalidParameter("invalid pre-applied camera WB"));
            }
            gains[c] /= applied;
        }
        gains[3] = gains[1];
    }
    if gains.iter().any(|value| !value.is_finite() || *value <= 0.) {
        return Err(Error::InvalidParameter("invalid effective development WB"));
    }
    Ok(gains.map(f64::from))
}

/// Restores green-relative light from pinned LibRaw's highlight-safe WB normalization.
fn libraw_green_scale(wb: [f64; 4]) -> Result<f64, Error> {
    let wb = wb.map(|value| value as f32);
    if wb.iter().any(|value| !value.is_finite() || *value <= 0.) {
        return Err(Error::InvalidParameter(
            "development WB must be positive finite f32",
        ));
    }
    let maximum = wb.into_iter().fold(0_f32, f32::max);
    if maximum <= 0.00001 {
        // LibRaw skips gain normalization in this degenerate branch.
        return Ok(1.);
    }
    Ok(f64::from(maximum) / f64::from(wb[1]))
}

#[cfg(any(feature = "dng-sdk", test))]
fn libraw_flip_from_tiff(orientation: u32) -> Result<i32, Error> {
    if !(1..=8).contains(&orientation) {
        return Err(Error::Raw("invalid DNG orientation tag".into()));
    }
    Ok([0, 1, 3, 2, 4, 6, 7, 5][orientation as usize - 1])
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeView {
    pixels: *const u16,
    rgb: *const f32,
    width: u32,
    height: u32,
    maximum: u32,
    data_maximum: u32,
    warnings: u32,
    custom_demosaic: u32,
    pre_mul: [f64; 4],
}

#[repr(C)]
struct NativeThumbnail {
    data: *const u8,
    bytes: u32,
    width: u32,
    height: u32,
    flip: i32,
    color_space: i32,
    format: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailFormat {
    Jpeg,
    Rgb8([u32; 2]),
    Rgb16 {
        dimensions: [u32; 2],
        big_endian: bool,
    },
}

pub struct EmbeddedThumbnail {
    pub data: Vec<u8>,
    pub format: ThumbnailFormat,
    pub icc: Option<Vec<u8>>,
    pub flip: i32,
    pub color_space: i32,
}

unsafe extern "C" {
    fn antitone_raw_version() -> *const c_char;
    fn antitone_raw_unpack_backend(handle: *const c_void) -> *const c_char;
    fn antitone_raw_unpack_status(handle: *const c_void) -> c_int;
    fn antitone_raw_read_capture_time(
        path: *const c_char,
        capture_time: *mut u8,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn antitone_raw_open(
        path: *const c_char,
        metadata: *mut NativeMetadata,
        visitor: optics::TagVisitor,
        context: *mut c_void,
        error: *mut c_char,
        size: usize,
    ) -> *mut c_void;
    fn antitone_raw_thumbnail(
        handle: *mut c_void,
        preferred_edge: u32,
        thumbnail: *mut NativeThumbnail,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn antitone_raw_is_dng(handle: *const c_void) -> c_int;
    fn antitone_raw_data_offset(handle: *mut c_void) -> i64;
    fn antitone_raw_unpack(
        handle: *mut c_void,
        threads: c_int,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn antitone_raw_develop(
        handle: *mut c_void,
        wb: *const f64,
        output_color: c_int,
        threads: c_int,
        view: *mut NativeView,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn antitone_raw_freeze(handle: *mut c_void) -> u64;
    fn antitone_raw_free_image(handle: *mut c_void);
    fn antitone_raw_close(handle: *mut c_void);
}

#[cfg(feature = "dng-sdk")]
fn declares_dng(path: &Path) -> Result<bool, Error> {
    antitone_dng_sdk::declares_dng(path).map_err(|e| Error::Raw(format!("open: {e}")))
}

/// Read Exif DateTimeOriginal from the RAW container, without admitting development.
pub fn read_capture_time(path: &Path) -> Result<[u8; 19], Error> {
    #[cfg(feature = "dng-sdk")]
    if declares_dng(path)? {
        return antitone_dng_sdk::read_capture_time(path).map_err(|e| Error::Raw(e.to_string()));
    }
    let path = native_path(path)?;
    let mut time = [0; 20];
    let mut error = [0; 512];
    // The bridge writes at most the fixed 20-byte Exif field and retains no handle.
    let code = unsafe {
        antitone_raw_read_capture_time(
            path.as_ptr(),
            time.as_mut_ptr(),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    if code != 0 {
        return Err(native_error("read capture time", &error));
    }
    Ok(*time.first_chunk().expect("fixed EXIF timestamp storage"))
}

pub fn version() -> String {
    // LibRaw owns a static, NUL-terminated version string.
    unsafe { CStr::from_ptr(antitone_raw_version()) }
        .to_string_lossy()
        .into_owned()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DevelopmentPriority {
    #[default]
    Foreground,
    Background,
}

impl DevelopmentPriority {
    fn threads(self, cpus: usize) -> c_int {
        let cap = match self {
            Self::Foreground => 8,
            Self::Background => 2,
        };
        cpus.saturating_sub(2).max(1).min(cap) as c_int
    }

    /// Concurrent native owners split the reported budget; never below one thread.
    fn shared_threads(self, cpus: usize, share: usize) -> c_int {
        (self.threads(cpus) / share.max(1) as c_int).max(1)
    }
}

/// Implementation that produced camera samples, including successful fallback selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemosaicBackend {
    LibRaw,
    GpuDht,
    DngSdk,
}

struct LibRawHandle(NonNull<c_void>);

impl Drop for LibRawHandle {
    fn drop(&mut self) {
        // This is the handle's sole owner; all image borrows end before drop.
        unsafe { antitone_raw_close(self.0.as_ptr()) };
    }
}

enum Decoder {
    LibRaw(LibRawHandle),
    #[cfg(feature = "dng-sdk")]
    Dng(DngFile),
}

#[cfg(feature = "dng-sdk")]
struct DngFile {
    path: std::path::PathBuf,
    source: Option<Box<antitone_dng_sdk::Source>>,
}

#[cfg(feature = "dng-sdk")]
impl DngFile {
    fn open(path: &Path, white_balance: Option<[f64; 4]>) -> Result<RawFile, Error> {
        let header = antitone_dng_sdk::Header::read(
            path,
            sdk_options(white_balance)?,
            &antitone_dng_sdk::Cancellation::default(),
        )
        .map_err(|e| Error::Raw(e.to_string()))?;
        let file = Self {
            path: path.to_path_buf(),
            source: None,
        };
        RawFile::new(Decoder::Dng(file), Metadata::from_dng(header)?)
    }

    fn thumbnail(
        &self,
        capture_flip: i32,
        preferred_edge: u32,
    ) -> Result<Option<EmbeddedThumbnail>, Error> {
        let Some(preview) = antitone_dng_sdk::Preview::read(&self.path, preferred_edge)
            .map_err(|e| Error::Raw(e.to_string()))?
        else {
            return Ok(None);
        };
        let format = match preview.bits {
            0 => ThumbnailFormat::Jpeg,
            8 => ThumbnailFormat::Rgb8(preview.dimensions),
            16 => ThumbnailFormat::Rgb16 {
                dimensions: preview.dimensions,
                big_endian: preview.big_endian,
            },
            _ => return Err(Error::Raw("unsupported DNG preview depth".into())),
        };
        Ok(Some(EmbeddedThumbnail {
            format,
            data: preview.data,
            icc: preview.icc,
            flip: preview
                .orientation
                .map_or(Ok(capture_flip), libraw_flip_from_tiff)?,
            color_space: preview.color_space as i32,
        }))
    }
}

/// Mutable SDK ownership stays worker-local, unlike a consumed frozen source.
/// Concurrent use would break the bridge's lend contract; forbidding even
/// sequential thread migration is a deliberate conservative boundary, not a
/// LibRaw mandate (the pinned source uses no thread-local state). Before
/// relaxing it, audit migration safety, the lend-until-next-mutable-call
/// contract across calls, and DNG SDK/XMP transaction serialization.
/// ```compile_fail
/// fn send<T: Send>() {}
/// send::<antitone_raw::RawFile>();
/// ```
/// ```compile_fail
/// fn sync<T: Sync>() {}
/// sync::<antitone_raw::RawFile>();
/// ```
pub struct RawFile {
    decoder: Decoder,
    metadata: Metadata,
    unpacked: bool,
    priority: DevelopmentPriority,
    share: usize,
    camera_view: Option<NativeView>,
    #[cfg(feature = "gpu")]
    demosaicer: Option<std::sync::Arc<demosaic::Demosaicer>>,
    correction: Option<EmbeddedLensGeometry>,
    corrected: Option<lens_source::CorrectedImage>,
}

impl RawFile {
    pub fn metadata(&self) -> Metadata {
        self.metadata
    }

    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::open_mode(path, true, None)
    }

    /// Diagnostic baseline only; ordinary source acquisition always uses automatic correction.
    pub fn open_uncorrected(path: &Path) -> Result<Self, Error> {
        Self::open_mode(path, false, None)
    }

    pub fn open_with_wb(path: &Path, wb: Option<[f64; 4]>) -> Result<Self, Error> {
        Self::open_mode(path, true, wb)
    }

    fn open_mode(
        source_path: &Path,
        lens_correction: bool,
        white_balance: Option<[f64; 4]>,
    ) -> Result<Self, Error> {
        #[cfg(feature = "dng-sdk")]
        if lens_correction && declares_dng(source_path)? {
            return DngFile::open(source_path, white_balance);
        }
        #[cfg(not(feature = "dng-sdk"))]
        let _ = white_balance;
        let path = native_path(source_path)?;
        let mut metadata = std::mem::MaybeUninit::<NativeMetadata>::zeroed();
        let mut capture = optics::Capture::default();
        let mut error = [0; 512];
        // The bridge fills metadata on success and borrows capture only during this call.
        let handle = unsafe {
            antitone_raw_open(
                path.as_ptr(),
                metadata.as_mut_ptr(),
                optics::visit,
                std::ptr::from_mut(&mut capture).cast(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        let handle =
            LibRawHandle(NonNull::new(handle).ok_or_else(|| native_error("open", &error))?);
        let mut metadata = Metadata::from_native(unsafe { metadata.assume_init() });
        if capture.panicked {
            return Err(Error::Raw("embedded optics capture panicked".into()));
        }
        if unsafe { antitone_raw_is_dng(handle.0.as_ptr()) } != 0 {
            #[cfg(feature = "dng-sdk")]
            if lens_correction {
                return Err(Error::Raw(
                    "DNG has no DNGVersion declaration in IFD0".into(),
                ));
            }
        } else {
            let offset = unsafe { antitone_raw_data_offset(handle.0.as_ptr()) };
            metadata.optics = capture.resolve(&metadata.make(), offset);
        }
        metadata.lens_disabled = u32::from(!lens_correction);
        Self::new(Decoder::LibRaw(handle), metadata)
    }

    fn new(decoder: Decoder, metadata: Metadata) -> Result<Self, Error> {
        Ok(Self {
            decoder,
            metadata,
            unpacked: false,
            priority: DevelopmentPriority::default(),
            share: 1,
            camera_view: None,
            #[cfg(feature = "gpu")]
            demosaicer: None,
            correction: metadata.lens_geometry()?,
            corrected: None,
        })
    }

    /// Prefer the smallest preview reaching the requested long edge, or the largest fallback.
    pub fn embedded_thumbnail(
        &mut self,
        preferred_edge: u32,
    ) -> Result<Option<EmbeddedThumbnail>, Error> {
        let handle = match &self.decoder {
            Decoder::LibRaw(handle) => handle,
            #[cfg(feature = "dng-sdk")]
            Decoder::Dng(dng) => return dng.thumbnail(self.metadata.flip, preferred_edge),
        };
        let mut thumbnail = std::mem::MaybeUninit::<NativeThumbnail>::zeroed();
        let mut error = [0; 512];
        // Only a bounded embedded JPEG/RGB8 payload is extracted; the sensor stays untouched.
        let code = unsafe {
            antitone_raw_thumbnail(
                handle.0.as_ptr(),
                preferred_edge,
                thumbnail.as_mut_ptr(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if code != 0 {
            return Err(native_error("embedded thumbnail", &error));
        }
        let thumbnail = unsafe { thumbnail.assume_init() };
        if thumbnail.data.is_null() {
            return Ok(None);
        }
        // Copy the handle-owned bytes before another extraction or closing the unique handle.
        let data = unsafe { std::slice::from_raw_parts(thumbnail.data, thumbnail.bytes as usize) }
            .to_vec();
        let format = match thumbnail.format {
            1 => ThumbnailFormat::Jpeg,
            2 => ThumbnailFormat::Rgb8([thumbnail.width, thumbnail.height]),
            _ => return Err(Error::Raw("unsupported embedded preview format".into())),
        };
        Ok(Some(EmbeddedThumbnail {
            data,
            format,
            icc: None,
            flip: thumbnail.flip,
            color_space: thumbnail.color_space,
        }))
    }

    pub fn source_layout(&self) -> Result<([u32; 2], Rect), Error> {
        if let Some(correction) = &self.correction {
            let [width, height] = correction.size();
            return Ok(([width, height], [0, 0, width, height].into()));
        }
        Ok((
            [self.metadata.width, self.metadata.height],
            self.metadata.native_image_area()?,
        ))
    }

    pub fn white_balance(&self, requested: [f64; 4]) -> [f64; 4] {
        #[cfg(feature = "dng-sdk")]
        if let Some(header) = self.metadata.sdk {
            let [r, g, b] = header.white_balance;
            return [r, g, b, g];
        }
        requested
    }

    /// Changes resource scheduling only, never development settings or cached pixels.
    pub fn set_development_priority(&mut self, priority: DevelopmentPriority) {
        self.priority = priority;
    }

    /// Divides the execution budget across concurrent native owners. Resource
    /// scheduling only, exactly like [`Self::set_development_priority`].
    pub fn set_development_share(&mut self, share: usize) {
        self.share = share.max(1);
    }

    fn call_threads(&self) -> c_int {
        self.priority.shared_threads(
            std::thread::available_parallelism().map_or(1, usize::from),
            self.share,
        )
    }

    pub fn ensure_unpacked(&mut self) -> Result<(), Error> {
        let handle = match &self.decoder {
            Decoder::LibRaw(handle) => handle.0.as_ptr(),
            // SDK decode/develop is one transaction in the development phase.
            #[cfg(feature = "dng-sdk")]
            Decoder::Dng(_) => return Ok(()),
        };
        if self.unpacked {
            return Ok(());
        }
        let mut error = [0; 512];
        // This uniquely owned handle decodes once for subsequent camera development.
        let code = unsafe {
            antitone_raw_unpack(handle, self.call_threads(), error.as_mut_ptr(), error.len())
        };
        if code != 0 {
            return Err(native_error("unpack", &error));
        }
        // Both diagnostic values belong to this still-live, uniquely owned decoder.
        let backend = unsafe { CStr::from_ptr(antitone_raw_unpack_backend(handle)) };
        let status = unsafe { antitone_raw_unpack_status(handle) };
        log::debug!(
            "RAW unpack backend={} rawspeed_status={status}",
            backend.to_string_lossy()
        );
        self.unpacked = true;
        Ok(())
    }

    /// Successful camera-development path, not merely an attempted accelerator.
    pub fn demosaic_backend(&self) -> Option<DemosaicBackend> {
        #[cfg(feature = "dng-sdk")]
        if let Decoder::Dng(dng) = &self.decoder {
            return dng.source.as_ref().map(|_| DemosaicBackend::DngSdk);
        }
        self.camera_view.map(|view| {
            if view.custom_demosaic != 0 {
                DemosaicBackend::GpuDht
            } else {
                DemosaicBackend::LibRaw
            }
        })
    }

    #[cfg(feature = "gpu")]
    pub fn set_demosaicer(&mut self, demosaicer: Option<std::sync::Arc<demosaic::Demosaicer>>) {
        self.demosaicer = demosaicer;
    }

    pub fn develop_camera(&mut self, white_balance: [f64; 4]) -> Result<Developed<'_>, Error> {
        self.develop(white_balance, 0)
    }

    pub fn develop_srgb_reference(
        &mut self,
        white_balance: [f64; 4],
    ) -> Result<Developed<'_>, Error> {
        self.develop(white_balance, 1)
    }

    fn develop(
        &mut self,
        white_balance: [f64; 4],
        output_color: c_int,
    ) -> Result<Developed<'_>, Error> {
        let threads = self.call_threads();
        let handle = match &mut self.decoder {
            Decoder::LibRaw(handle) => handle.0,
            #[cfg(feature = "dng-sdk")]
            Decoder::Dng(dng) => {
                if output_color != 0 {
                    return Err(Error::Raw(
                        "SDK camera development is not a LibRaw sRGB reference".into(),
                    ));
                }
                let source = antitone_dng_sdk::Source::develop_with_threads(
                    &dng.path,
                    sdk_options(Some(white_balance))?,
                    &antitone_dng_sdk::Cancellation::default(),
                    threads as u32,
                )
                .map_err(|e| Error::Raw(e.to_string()))?;
                log::debug!(
                    size:? = source.dimensions(),
                    priority:? = self.priority,
                    timings:? = source.timings();
                    "dng_development"
                );

                self.metadata = Metadata::from_dng(source.header())?;
                dng.source = Some(Box::new(source));
                self.unpacked = true;
                return self.camera_image();
            }
        };
        if white_balance
            .iter()
            .any(|v| !v.is_finite() || *v <= 0.0 || *v > f32::MAX as f64)
        {
            return Err(Error::Raw(
                "roll WB gains must be positive, finite f32 values".into(),
            ));
        }
        let started = std::time::Instant::now();
        self.ensure_unpacked()?;
        let unpack_seconds = started.elapsed().as_secs_f64();
        let tick = std::time::Instant::now();
        self.camera_view = None;
        self.corrected = None;
        let mut view = std::mem::MaybeUninit::<NativeView>::zeroed();
        let mut error = [0; 512];
        #[cfg(feature = "gpu")]
        let code = unsafe {
            demosaic::develop(
                handle,
                self.demosaicer.as_deref(),
                &white_balance,
                output_color,
                threads,
                view.as_mut_ptr(),
                &mut error,
            )
        };
        // A successful bridge call lends its image until the next mutable call or handle destruction.
        #[cfg(not(feature = "gpu"))]
        let code = unsafe {
            antitone_raw_develop(
                handle.as_ptr(),
                white_balance.as_ptr(),
                output_color,
                threads,
                view.as_mut_ptr(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if code != 0 {
            return Err(native_error("develop", &error));
        }
        let view = unsafe { view.assume_init() };
        log::debug!(
            width = view.width,
            height = view.height,
            priority:? = self.priority,
            threads,
            unpack_seconds,
            process_seconds = tick.elapsed().as_secs_f64(),
            demosaic = if view.custom_demosaic != 0 { "gpu-dht" } else { "libraw" };
            "raw_development"
        );

        if output_color == 0 {
            if let Some(geometry) = &self.correction {
                let started = std::time::Instant::now();
                let original = self.borrow_view(view)?;
                let corrected = lens_source::reconstruct(&original, geometry, threads as usize)?;
                // The immutable f32 raster replaces LibRaw's RGB16 allocation.
                unsafe { antitone_raw_free_image(handle.as_ptr()) };
                self.camera_view = Some(NativeView {
                    pixels: std::ptr::null(),
                    rgb: std::ptr::null(),
                    ..view
                });
                log::debug!(
                    width = corrected.size[0],
                    height = corrected.size[1],
                    reconstruction_seconds = started.elapsed().as_secs_f64(),
                    corrected_bytes = corrected.pixels.capacity() * size_of::<[f32; 3]>(),
                    native_image_retained = false;
                    "embedded_lens_development"
                );

                self.corrected = Some(corrected);
            } else {
                self.camera_view = Some(view);
            }
            return self.camera_image();
        }
        self.borrow_view(view)
    }

    pub fn freeze(self) -> Result<FrozenRaw, Error> {
        let mut raw = self;
        #[cfg(feature = "gpu")]
        {
            raw.demosaicer = None;
        }
        if !raw.unpacked {
            return Err(Error::Raw("cannot freeze a source before unpacking".into()));
        }
        let image = raw.camera_image()?;
        if [image.width, image.height] != raw.metadata.source_dimensions()? {
            return Err(Error::Raw(
                "camera development dimensions disagree with metadata".into(),
            ));
        }
        let retained_bytes = match &mut raw.decoder {
            Decoder::LibRaw(handle) => {
                // Release the input without invalidating the developed camera pixels.
                let bytes = unsafe { antitone_raw_freeze(handle.0.as_ptr()) };
                let extra = (raw
                    .corrected
                    .as_ref()
                    .map_or(0, |image| image.retained_bytes())
                    + raw
                        .correction
                        .as_ref()
                        .map_or(0, |geometry| geometry.retained_bytes()))
                    as u64;
                (bytes != 0).then(|| bytes.checked_add(extra)).flatten()
            }
            #[cfg(feature = "dng-sdk")]
            Decoder::Dng(dng) => {
                dng.path = Default::default();
                dng.source.as_ref().and_then(|image| {
                    image
                        .retained_bytes()
                        .checked_add(size_of::<antitone_dng_sdk::Source>() as u64)
                })
            }
        };
        Ok(FrozenRaw {
            raw,
            retained_bytes,
        })
    }

    /// Borrows the cached camera development without rerunning LibRaw.
    pub fn camera_image(&self) -> Result<Developed<'_>, Error> {
        #[cfg(feature = "dng-sdk")]
        if let Decoder::Dng(dng) = &self.decoder
            && let Some(source) = &dng.source
        {
            let [width, height] = source.dimensions();
            let [r, g, b] = source.white_balance();
            return Ok(Developed {
                pixels: &[],
                continuous: Some(source.camera_rgb()),
                sample_scale: 65535.,
                width,
                height,
                maximum: 65535,
                data_maximum: 65535,
                warnings: 0,
                pre_mul: [r, g, b, g],
                _owner: PhantomData,
            });
        }
        if let Some(image) = &self.corrected {
            let view = self
                .camera_view
                .ok_or_else(|| Error::Raw("camera development is not available".into()))?;
            return Ok(Developed {
                pixels: &[],
                continuous: Some(&image.pixels),
                sample_scale: 1.,
                width: image.size[0],
                height: image.size[1],
                maximum: view.maximum,
                data_maximum: view.data_maximum,
                warnings: view.warnings,
                pre_mul: view.pre_mul,
                _owner: PhantomData,
            });
        }
        self.borrow_view(
            self.camera_view
                .ok_or_else(|| Error::Raw("camera development is not available".into()))?,
        )
    }

    fn borrow_view(&self, view: NativeView) -> Result<Developed<'_>, Error> {
        let count = (view.width as usize)
            .checked_mul(view.height as usize)
            .and_then(|v| v.checked_mul(4))
            .filter(|v| *v > 0 && *v <= isize::MAX as usize / size_of::<u16>())
            .ok_or_else(|| Error::Raw("invalid developed-image dimensions".into()))?;
        if view.pixels.is_null() && view.rgb.is_null() {
            return Err(Error::Raw("missing developed pixels".into()));
        }
        Ok(Developed {
            pixels: if view.pixels.is_null() {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(view.pixels, count) }
            },
            continuous: if view.rgb.is_null() {
                None
            } else {
                Some(unsafe { std::slice::from_raw_parts(view.rgb.cast(), count / 4) })
            },
            sample_scale: 1.,
            width: view.width,
            height: view.height,
            maximum: view.maximum,
            data_maximum: view.data_maximum,
            warnings: view.warnings,
            pre_mul: view.pre_mul,
            _owner: PhantomData,
        })
    }
}

/// Consumed native ownership with no path back to mutable SDK access.
pub struct FrozenRaw {
    raw: RawFile,
    retained_bytes: Option<u64>,
}

// SAFETY: construction consumes the unique RawFile after successful unpack/camera
// development and view validation. No method exposes RawFile, its handle or mutable
// SDK access. RGB borrows keep this owner alive and read immutable developed pixels.
// Safe Rust publication provides synchronization. The pinned libraw_r instance owns
// its unpacker/TLS data; destruction frees instance-owned resources without creator-
// thread affinity, and can occur only after the last owner/borrow has retired.
unsafe impl Send for FrozenRaw {}

unsafe impl Sync for FrozenRaw {}

impl FrozenRaw {
    pub fn retained_bytes(&self) -> Option<u64> {
        self.retained_bytes
    }

    pub fn metadata(&self) -> Metadata {
        self.raw.metadata
    }

    pub fn demosaic_backend(&self) -> DemosaicBackend {
        self.raw
            .demosaic_backend()
            .expect("frozen source has completed camera development")
    }

    pub fn camera_image(&self) -> Result<Developed<'_>, Error> {
        self.raw.camera_image()
    }
}

pub struct Developed<'a> {
    pixels: &'a [u16],
    continuous: Option<&'a [[f32; 3]]>,
    sample_scale: f32,
    pub width: u32,
    pub height: u32,
    pub maximum: u32,
    pub data_maximum: u32,
    pub warnings: u32,
    pub pre_mul: [f64; 4],
    _owner: PhantomData<&'a RawFile>,
}

impl Developed<'_> {
    pub fn is_continuous(&self) -> bool {
        self.continuous.is_some() || self.sample_scale != 1.
    }

    pub fn with_source_scale(mut self, gain: f64) -> Result<Self, Error> {
        let scale = self.sample_scale * gain as f32;
        if !scale.is_finite() || scale <= 0. {
            return Err(Error::InvalidParameter(
                "source scale exceeds floating-point range",
            ));
        }
        self.sample_scale = scale;
        Ok(self)
    }

    pub fn pixel_codes(&self, x: u32, y: u32) -> Result<[u16; 4], Error> {
        if self.is_continuous() {
            return Err(Error::Raw(
                "camera samples are continuous, not RGB16 codes".into(),
            ));
        }
        if x >= self.width || y >= self.height {
            return Err(Error::Raw("pixel outside developed image".into()));
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        Ok(self.pixels[offset..offset + 4].try_into().unwrap())
    }

    pub fn read_codes(&self, area: Rect) -> Result<Vec<[u16; 4]>, Error> {
        if self.is_continuous() {
            return Err(Error::Raw(
                "camera samples are continuous, not RGB16 codes".into(),
            ));
        }
        if area.width == 0
            || area.height == 0
            || area
                .x
                .checked_add(area.width)
                .is_none_or(|end| end > self.width)
            || area
                .y
                .checked_add(area.height)
                .is_none_or(|end| end > self.height)
        {
            return Err(Error::InvalidParameter(
                "camera code rectangle outside developed image",
            ));
        }
        let width = area.width as usize;
        let pitch = self.width as usize;
        let pixels = self.pixels.as_chunks::<4>().0;
        let mut codes = Vec::with_capacity(width * area.height as usize);
        for y in area.y..area.bottom() {
            let start = y as usize * pitch + area.x as usize;
            codes.extend_from_slice(&pixels[start..start + width]);
        }
        Ok(codes)
    }

    /// Camera values on the shared 65535-unit scale, retaining fractional/above-white light.
    pub fn pixel_samples(&self, x: u32, y: u32) -> Result<[f32; 4], Error> {
        if x >= self.width || y >= self.height {
            return Err(Error::Raw("pixel outside developed image".into()));
        }
        if let Some(pixels) = self.continuous {
            let [r, g, b] = pixels[y as usize * self.width as usize + x as usize];
            return Ok([
                r * self.sample_scale,
                g * self.sample_scale,
                b * self.sample_scale,
                0.,
            ]);
        }
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        Ok(std::array::from_fn(|channel| {
            f32::from(self.pixels[offset + channel]) * self.sample_scale
        }))
    }

    /// Copy original camera cells in code units to the supplied row-strided buffer.
    pub fn copy_samples(
        &self,
        area: Rect,
        output: &mut [[f32; 4]],
        stride: usize,
    ) -> Result<(), Error> {
        if area.width == 0
            || area.height == 0
            || area
                .x
                .checked_add(area.width)
                .is_none_or(|v| v > self.width)
            || area
                .y
                .checked_add(area.height)
                .is_none_or(|v| v > self.height)
            || stride < area.width as usize
            || (area.height as usize)
                .checked_mul(stride)
                .is_none_or(|n| n > output.len())
        {
            return Err(Error::InvalidParameter("invalid camera sample destination"));
        }
        for (dy, row) in output
            .chunks_exact_mut(stride)
            .take(area.height as usize)
            .enumerate()
        {
            let start = (area.y as usize + dy) * self.width as usize + area.x as usize;
            let row = &mut row[..area.width as usize];
            if let Some(pixels) = self.continuous {
                for (out, rgb) in row
                    .iter_mut()
                    .zip(&pixels[start..start + area.width as usize])
                {
                    *out = [
                        rgb[0] * self.sample_scale,
                        rgb[1] * self.sample_scale,
                        rgb[2] * self.sample_scale,
                        0.,
                    ];
                }
            } else {
                let samples = &self.pixels[start * 4..(start + row.len()) * 4];
                for (out, codes) in row.iter_mut().zip(samples.as_chunks::<4>().0) {
                    *out = std::array::from_fn(|c| f32::from(codes[c]) * self.sample_scale);
                }
            }
        }
        Ok(())
    }

    pub fn pixel(&self, x: u32, y: u32) -> Result<DVec3, Error> {
        let [r, g, b, _] = self.pixel_samples(x, y)?;
        Ok(DVec3::new(r as f64, g as f64, b as f64) / 65535.0)
    }
}

#[cfg(test)]
#[path = "raw/copy_samples_tests.rs"]
mod copy_samples_tests;

#[cfg(feature = "dng-sdk")]
fn sdk_options(wb: Option<[f64; 4]>) -> Result<antitone_dng_sdk::Options, Error> {
    if let Some(wb) = wb
        && (wb.iter().any(|v| !v.is_finite() || *v <= 0.) || wb[1] != wb[3])
    {
        return Err(Error::Raw(
            "SDK development needs one positive gain per RGB channel; green gains must match"
                .into(),
        ));
    }
    Ok(antitone_dng_sdk::Options {
        max_pixels: u32::MAX,
        white_balance: wb.map(|[r, g, b, _]| [r, g, b]),
    })
}

fn ffi_string(bytes: &[c_char]) -> String {
    // The bridge always NUL-terminates fixed-size text fields and error buffers.
    unsafe { CStr::from_ptr(bytes.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn native_path(path: &Path) -> Result<CString, Error> {
    CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| Error::Raw("source path contains NUL".into()))
}

fn native_error(operation: &str, error: &[c_char]) -> Error {
    let message = ffi_string(error);
    log::warn!(
        operation,
        error = message.as_str();
        "raw_failed"
    );
    Error::Raw(format!("{operation}: {message}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_root() -> &'static Path {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
    }

    #[test]
    fn tiff_orientation_maps_to_all_libraw_flip_codes() {
        let actual: Vec<_> = (1..=8)
            .map(|tiff| libraw_flip_from_tiff(tiff).unwrap())
            .collect();
        assert_eq!(actual, [0, 1, 3, 2, 4, 6, 7, 5]);
        assert!(libraw_flip_from_tiff(0).is_err());
        assert!(libraw_flip_from_tiff(9).is_err());
    }

    fn metadata_fixture() -> Metadata {
        // All fields are numeric or char arrays, so zero is a valid fixture representation.
        let mut m = Metadata::from_native(unsafe { std::mem::zeroed() });
        m.width = 8704;
        m.height = 6144;
        m.inset_left = 12;
        m.inset_top = 12;
        m.inset_width = 8640;
        m.inset_height = 5760;
        m.rgb_cam = DMat3::IDENTITY.to_cols_array();
        m
    }

    #[test]
    fn as_shot_wb_aliases_only_an_unspecified_second_green_on_three_color_sources() {
        let mut m = metadata_fixture();
        m.colors = 3;
        m.cam_mul = [2., 1.25, 1.5, 0.];
        assert_eq!(m.as_shot_wb(), [2., 1.25, 1.5, 1.25]);
        assert_eq!(m.cam_mul, [2., 1.25, 1.5, 0.]);
        for gain in [0.75, -1., f64::NAN, f64::INFINITY] {
            m.cam_mul[3] = gain;
            assert_eq!(
                m.as_shot_wb().map(f64::to_bits),
                m.cam_mul.map(f64::to_bits)
            );
        }
        m.colors = 4;
        m.cam_mul[3] = 0.;
        assert_eq!(m.as_shot_wb(), m.cam_mul);
        m.colors = 3;
        for channel in 0..3 {
            for gain in [0., -1., f64::NAN, f64::INFINITY] {
                m.cam_mul = [2., 1.25, 1.5, 0.];
                m.cam_mul[channel] = gain;
                let wb = m.as_shot_wb();
                assert_eq!(wb[channel].to_bits(), gain.to_bits());
                assert_eq!(wb[3].to_bits(), m.cam_mul[1].to_bits());
            }
        }
    }

    #[test]
    fn authored_dng_thumbnail_extraction_keeps_sensor_and_development_untouched() {
        let root = workspace_root().join("tests/fixtures/raw");
        let path = root.join("preview.dng");
        let original = std::fs::read(&path).unwrap();
        let mut raw = RawFile::open(&path).unwrap();
        let thumbnail = raw.embedded_thumbnail(256).unwrap().unwrap();
        assert_eq!((thumbnail.flip, thumbnail.color_space), (6, 1));
        assert!(!raw.unpacked);
        assert!(raw.camera_image().is_err());
        assert_eq!(
            raw.embedded_thumbnail(256).unwrap().unwrap().data,
            thumbnail.data
        );
        let mut plain = RawFile::open(&root.join("patches.dng")).unwrap();
        let expected = plain.develop_camera([1.; 4]).unwrap();
        let actual = raw.develop_camera([1.; 4]).unwrap();
        for y in 0..192 {
            for x in 0..256 {
                assert_eq!(
                    actual.pixel_samples(x, y).unwrap(),
                    expected.pixel_samples(x, y).unwrap()
                );
            }
        }
        assert_eq!(
            raw.embedded_thumbnail(256).unwrap().unwrap().data,
            thumbnail.data
        );
        drop(raw);
        assert_eq!(
            image::load_from_memory(&thumbnail.data)
                .unwrap()
                .to_rgb8()
                .dimensions(),
            (16, 8)
        );
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn authored_jpeg_selection_prefers_the_smallest_sufficient_preview_or_largest_tiny_fallback() {
        fn u16_at(bytes: &[u8], offset: usize) -> u16 {
            u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
        }
        fn u32_at(bytes: &[u8], offset: usize) -> u32 {
            u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
        }
        for (subfile_type, dimensions, preferred_edge, expected) in [
            (1, vec![[512, 344], [160, 120], [320, 216]], 256, [320, 216]),
            (1, vec![[512, 344], [160, 120], [320, 216]], 144, [160, 120]),
            (1, vec![[320, 216], [512, 344]], 256, [320, 216]),
            (1, vec![[320, 216], [512, 344]], 768, [512, 344]),
            (1, vec![[2049, 64], [160, 120]], 256, [2049, 64]),
            (1, vec![[8193, 64], [160, 120]], 256, [160, 120]),
            (1, vec![], 256, [16, 8]),
            // Only the SDK reader interprets DNG alternative renderings.
            #[cfg(feature = "dng-sdk")]
            (0x10001, vec![[400, 300]], 256, [16, 8]),
        ] {
            let path = workspace_root().join("tests/fixtures/raw/preview.dng");
            let mut bytes = std::fs::read(path).unwrap();
            // Chain additional authored JPEG IFDs after the fixture's tiny preview;
            // all original sensor data, metadata and absolute TIFF payload offsets stay intact.
            let root = u32_at(&bytes, 4) as usize;
            let root_link = root + 2 + 12 * usize::from(u16_at(&bytes, root));
            let preview = u32_at(&bytes, root_link) as usize;
            let fields = usize::from(u16_at(&bytes, preview));
            let ifd_bytes = 2 + 12 * fields + 4;
            let template = bytes[preview..preview + ifd_bytes].to_vec();
            let mut link = preview + 2 + 12 * fields;
            for [width, height] in dimensions {
                let mut jpeg = Vec::new();
                image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
                    .encode(
                        &vec![127; width as usize * height as usize * 3],
                        width,
                        height,
                        image::ExtendedColorType::Rgb8,
                    )
                    .unwrap();
                if !bytes.len().is_multiple_of(2) {
                    bytes.push(0);
                }
                let start = bytes.len();
                bytes[link..link + 4].copy_from_slice(&(start as u32).to_le_bytes());
                bytes.extend_from_slice(&template);
                for index in 0..fields {
                    let offset = start + 2 + index * 12;
                    let value = match u16_at(&bytes, offset) {
                        254 => subfile_type,
                        256 => width,
                        257 => height,
                        513 => (start + ifd_bytes) as u32,
                        514 => jpeg.len() as u32,
                        _ => continue,
                    };
                    bytes[offset + 8..offset + 12].copy_from_slice(&value.to_le_bytes());
                }
                bytes.extend_from_slice(&jpeg);
                link = start + 2 + 12 * fields;
            }
            // An open writer handle would deny the native reader its own open on Windows.
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("fixture.dng");
            std::fs::write(&path, bytes).unwrap();
            let mut raw = RawFile::open(&path).unwrap();
            let thumbnail = raw.embedded_thumbnail(preferred_edge).unwrap().unwrap();
            let image = image::load_from_memory(&thumbnail.data).unwrap();
            assert_eq!([image.width(), image.height()], expected);
            assert!(!raw.unpacked);
            assert!(raw.camera_image().is_err());
        }
    }

    #[test]
    fn bridge_layout_matches_native_static_assertions() {
        assert_eq!(size_of::<NativeMetadata>(), 520);
        assert_eq!(size_of::<optics::NativeTag>(), 40);
        assert_eq!(size_of::<NativeView>(), 72);
        assert_eq!(size_of::<NativeThumbnail>(), 32);
    }

    #[test]
    #[ignore = "read-only local RAW embedded extraction and unchanged camera development"]
    fn embedded_jpeg_does_not_unpack_or_change_camera_development() {
        let path = workspace_root().join("samples/DSC04378.ARW");
        let sample = |extract: bool| {
            let mut raw = RawFile::open(&path).unwrap();
            let metadata = raw.metadata;
            if extract {
                let jpeg = raw.embedded_thumbnail(256).unwrap().unwrap();
                assert!(jpeg.data.starts_with(&[0xff, 0xd8]));
                println!(
                    "embedded_native bytes={} flip={} color_space={}",
                    jpeg.data.len(),
                    jpeg.flip,
                    jpeg.color_space
                );
                assert!(!raw.unpacked && raw.camera_view.is_none());
                assert_eq!(format!("{:?}", raw.metadata), format!("{metadata:?}"));
            }
            let image = raw.develop_camera(metadata.cam_mul).unwrap();
            let coordinates = [(0, 0), (100, 100), (1000, 1000), (4000, 2600), (8000, 5500)];
            coordinates.map(|(x, y)| image.pixel_codes(x, y).unwrap())
        };
        assert_eq!(sample(true), sample(false));
    }

    #[test]
    fn metadata_inset_is_not_a_user_crop_and_invalid_geometry_is_rejected() {
        let mut m = metadata_fixture();
        assert_eq!(
            m.image_area().unwrap(),
            Rect {
                x: 12,
                y: 12,
                width: 8640,
                height: 5760
            }
        );
        m.left_margin = 4;
        assert_eq!(m.image_area().unwrap().x, 8);
        m.inset_left = 0;
        assert!(m.image_area().is_err());
        m.inset_width = 0;
        m.inset_height = 0;
        assert_eq!(
            m.image_area().unwrap(),
            Rect {
                x: 0,
                y: 0,
                width: 8704,
                height: 6144
            }
        );
    }

    #[test]
    fn libraw_inset_with_an_unknown_origin_uses_the_full_decoded_image() {
        for (left, top) in [(65535, 65535), (65535, 12), (12, 65535)] {
            let mut m = metadata_fixture();
            m.width = 6024;
            m.height = 4024;
            m.raw_width = 6048;
            m.raw_height = 4040;
            m.left_margin = 8;
            m.top_margin = 4;
            m.inset_left = left;
            m.inset_top = top;
            m.inset_width = 6000;
            m.inset_height = 3376;
            assert_eq!(
                m.native_image_area().unwrap(),
                Rect {
                    x: 0,
                    y: 0,
                    width: 6024,
                    height: 4024,
                },
                "inset origin ({left}, {top})"
            );
        }
    }

    #[test]
    fn positioned_metadata_insets_still_reject_incomplete_or_out_of_bounds_geometry() {
        for (left, top, width, height) in [
            (12, 12, 0, 5760),
            (12, 12, 8640, 0),
            (12, 12, 8704, 5760),
            (12, 12, 8640, 6144),
            (65534, 12, 8640, 5760),
            (65536, 12, 8640, 5760),
            (u32::MAX, 12, 8640, 5760),
        ] {
            let mut m = metadata_fixture();
            m.inset_left = left;
            m.inset_top = top;
            m.inset_width = width;
            m.inset_height = height;
            assert!(
                m.native_image_area().is_err(),
                "inset ({left}, {top}, {width}, {height})"
            );
        }
    }

    #[test]
    fn integer_camera_pixels_report_exact_codes_and_reject_outside_coordinates() {
        let pixels: Vec<u16> = (0..16)
            .flat_map(|v| [v * 1000, v * 2000, v * 3000, 0])
            .collect();
        let developed = Developed {
            pixels: &pixels,
            continuous: None,
            sample_scale: 1.,
            width: 4,
            height: 4,
            maximum: 0,
            data_maximum: 0,
            warnings: 0,
            pre_mul: [1.0; 4],
            _owner: PhantomData,
        };
        assert_eq!(
            developed.pixel_codes(1, 1).unwrap(),
            [5000, 10000, 15000, 0]
        );
        assert!(developed.pixel_codes(4, 0).is_err());
        assert!(developed.pixel(4, 0).is_err());
    }

    #[test]
    fn development_threads_are_bounded_and_leave_foreground_capacity() {
        for cpus in 0..=128 {
            for (priority, cap) in [
                (DevelopmentPriority::Foreground, 8),
                (DevelopmentPriority::Background, 2),
            ] {
                let count = priority.threads(cpus);
                assert!((1..=cap).contains(&count));
                assert!(count as usize <= cpus.saturating_sub(2).max(1));
                for share in 0..=8 {
                    let shared = priority.shared_threads(cpus, share);
                    assert!((1..=count).contains(&shared));
                }
            }
        }
        assert_eq!(DevelopmentPriority::Foreground.threads(18), 8);
        assert_eq!(DevelopmentPriority::Background.threads(18), 2);
        assert_eq!(DevelopmentPriority::Foreground.threads(4), 2);
        assert_eq!(DevelopmentPriority::Foreground.threads(3), 1);
        assert_eq!(DevelopmentPriority::Foreground.shared_threads(18, 0), 8);
        assert_eq!(DevelopmentPriority::Foreground.shared_threads(18, 1), 8);
        assert_eq!(DevelopmentPriority::Foreground.shared_threads(18, 2), 4);
        assert_eq!(DevelopmentPriority::Background.shared_threads(18, 2), 1);
        assert_eq!(DevelopmentPriority::Foreground.shared_threads(18, 8), 1);
    }

    #[test]
    #[ignore = "read-only local Canon/Nikon/Olympus/Panasonic RAW samples; decode and camera development"]
    fn vendor_samples_develop_through_the_accepted_camera_domain() {
        // Three-colour integer Bayer bodies across four vendors and every accepted
        // container variant: 12-bit compressed NEF, Olympus hi-res ORF, Panasonic
        // crop modes and both current RW2 decoders, plus actual camera-scanned negatives.
        let samples = [
            (
                "samples/raw-downloads/canon/5dmk2-raw.CR2",
                ("Canon", "EOS 5D Mark II", 14),
            ),
            (
                "samples/raw-downloads/canon/eosr-raw-iso100.CR3",
                ("Canon", "EOS R", 14),
            ),
            (
                "samples/raw-downloads/canon/eosr-craw-iso100.CR3",
                ("Canon", "EOS R", 14),
            ),
            (
                "samples/raw-downloads/canon/r6-raw-nocrop-nodual.CR3",
                ("Canon", "EOS R6", 14),
            ),
            (
                "samples/raw-downloads/nikon/d750-lossless-14bit.NEF",
                ("Nikon", "D750", 14),
            ),
            (
                "samples/raw-downloads/nikon/d750-compressed-12bit.NEF",
                ("Nikon", "D750", 12),
            ),
            (
                "samples/raw-downloads/nikon/d850-lossless-14bit.NEF",
                ("Nikon", "D850", 14),
            ),
            (
                "samples/raw-downloads/nikon/z7-lossless-14bit.NEF",
                ("Nikon", "Z 7", 14),
            ),
            (
                "samples/raw-downloads/negative-scans/negadoctor-challenge-canondslr.CR2",
                ("Canon", "EOS 600D", 14),
            ),
            (
                "samples/raw-downloads/negative-scans/negadoctor-snowy-day-d780.NEF",
                ("Nikon", "D780", 14),
            ),
            (
                "samples/raw-downloads/olympus/em1-16mp-12bit.ORF",
                ("Olympus", "E-M1", 12),
            ),
            (
                "samples/raw-downloads/olympus/em1m3-standard-20mp.ORF",
                ("Olympus", "E-M1MarkIII", 12),
            ),
            (
                "samples/raw-downloads/olympus/em1x-20mp.ORF",
                ("Olympus", "E-M1X", 12),
            ),
            (
                "samples/raw-downloads/panasonic/gh4-standard-16mp.RW2",
                ("Panasonic", "DMC-GH4", 12),
            ),
            (
                "samples/raw-downloads/panasonic/g9-standard-20mp.RW2",
                ("Panasonic", "DC-G9", 12),
            ),
            (
                "samples/raw-downloads/panasonic/gh5-standard-20mp.RW2",
                ("Panasonic", "DC-GH5", 12),
            ),
            (
                "samples/raw-downloads/panasonic/s5-fullframe.RW2",
                ("Panasonic", "DC-S5", 14),
            ),
            (
                "samples/raw-downloads/panasonic/gh6-25mp.RW2",
                ("Panasonic", "DC-GH6", 16),
            ),
            (
                "samples/raw-downloads/panasonic/s5m2-fullframe.RW2",
                ("Panasonic", "DC-S5M2", 14),
            ),
            (
                "samples/raw-downloads/panasonic/g9m2-25mp.RW2",
                ("Panasonic", "DC-G9M2", 16),
            ),
        ];
        for (path, (make, model, bps)) in samples {
            let local = workspace_root().join(path);
            let mut raw = RawFile::open(&local).unwrap();
            let metadata = raw.metadata;
            assert_eq!(metadata.make(), *make, "{path}");
            assert_eq!(metadata.model(), *model, "{path}");
            assert_eq!(metadata.raw_bps, bps, "{path}");
            // These samples exercise three-colour Bayer cameras.
            assert_eq!(metadata.colors, 3);
            assert_ne!(metadata.filters, 0);
            assert!(metadata.sony_lens_data().is_none(), "{path}");
            let wb = metadata.as_shot_wb();
            assert!(wb.iter().all(|v| v.is_finite() && *v > 0.), "{path}");
            let area = metadata.image_area().unwrap();
            assert!(area.width > 0 && area.height > 0, "{path}");
            // Development is repeatable and keeps the metadata-declared area.
            let first = raw.develop_camera(wb).unwrap();
            assert_eq!(
                [first.width, first.height],
                metadata.source_dimensions().unwrap(),
                "{path}"
            );
            let picks = [
                (area.x, area.y),
                (area.x + area.width / 2, area.y + area.height / 2),
                (area.x + area.width - 1, area.y + area.height - 1),
            ];
            let expected: Vec<_> = picks
                .into_iter()
                .map(|(x, y)| first.pixel_samples(x, y).unwrap())
                .collect();
            let second = raw.develop_camera(wb).unwrap();
            for ((x, y), value) in picks.into_iter().zip(expected) {
                assert_eq!(second.pixel_samples(x, y).unwrap(), value, "{path}");
            }
        }
    }

    #[test]
    fn libraw_freeze_requires_valid_camera_development_and_keeps_the_original_allocation() {
        let file = fixture::bayer_dng();
        let raw = RawFile::open_uncorrected(file.path()).unwrap();
        assert_eq!(raw.metadata.width, fixture::SIDE);
        assert!(raw.freeze().is_err());
        let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
        raw.ensure_unpacked().unwrap();
        assert!(raw.freeze().is_err());
        let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
        raw.develop_srgb_reference([1.0; 4]).unwrap();
        assert!(raw.freeze().is_err());
        let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
        raw.develop_camera([1.0; 4]).unwrap();
        raw.metadata.width -= 1;
        assert!(raw.freeze().is_err());
        let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
        raw.develop_camera([1.0; 4]).unwrap();
        let pointer = raw.camera_image().unwrap().pixels.as_ptr();
        let frozen = raw.freeze().unwrap();
        assert_eq!(frozen.camera_image().unwrap().pixels.as_ptr(), pointer);
    }

    #[test]
    fn missing_and_unrecognized_inputs_keep_useful_open_diagnostics() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-a-source-file.dng");
        let missing = RawFile::open(&path).err().unwrap().to_string();
        assert!(missing.contains("open: "), "{missing}");

        std::fs::write(&path, [0; 4096]).unwrap();
        let native = RawFile::open_uncorrected(&path).err().unwrap().to_string();
        let ordinary = RawFile::open(&path).err().unwrap().to_string();
        assert_eq!(ordinary, native);
    }
}
