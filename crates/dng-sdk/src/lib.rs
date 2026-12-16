//! Direct Adobe DNG SDK camera development and decode-free metadata inspection.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use antitone_native_logging as _;
use glam::DMat3;

mod identify;
pub use identify::declares_dng;

/// SDK build and stage/WB/precision interpretation, not a source-file revision.
pub const INTERPRETATION: &str = "adobe-dng-1.7.1.2768-float-bilinear-blend-highlights-v4";

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    Rejected(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("DNG development cancelled"),
            Self::Rejected(reason) => write!(f, "DNG development rejected: {reason}"),
        }
    }
}
impl std::error::Error for Error {}

/// Limits the main sensor, not total SDK metadata/scratch or process residency.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub max_pixels: u32,
    /// None selects AsShotNeutral. Post-opcode gains normalize by their minimum.
    pub white_balance: Option<[f64; 3]>,
}

/// Declared sensor metadata before SDK linearization.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capture {
    pub make: [c_char; 64],
    /// Camera model or UniqueCameraModel, NUL-terminated within the fixed buffer.
    pub model: [c_char; 64],
    pub capture_time: [u8; 20],
    pub bits_per_sample: u32,
    /// Row-major 2×2 RGB indices, or all zero for LinearRaw.
    pub cfa: [u8; 4],
    pub black: f64,
    pub white: f64,
}

/// Header/opcode-derived interpretation; inspecting it does not decode sensor pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    pub capture: Capture,
    pub dimensions: [u32; 2],
    pub original_dimensions: [u32; 2],
    pub active_origin: [u32; 2],
    pub default_crop: [u32; 4],
    pub orientation: u32,
    pub white_balance: [f64; 3],
    pub as_shot_wb: [f64; 3],
    pub camera_to_xyz_d50: DMat3,
    pub daylight_to_xyz_d50: DMat3,
    pub as_shot_to_xyz_d50: DMat3,
}

impl Header {
    pub fn read(path: &Path, options: Options, cancel: &Cancellation) -> Result<Self, Error> {
        let (path, options) = native_request(path, options, cancel, 1)?;
        let result = NativeAllocation::call(&path, &options, Operation::Inspect)?;
        Ok(Self::from_view(&result.view))
    }

    fn from_view(v: &NativeView) -> Self {
        Self {
            capture: v.capture,
            dimensions: [v.width, v.height],
            original_dimensions: [v.raw_width, v.raw_height],
            active_origin: [v.active_left, v.active_top],
            default_crop: [v.crop_left, v.crop_top, v.crop_width, v.crop_height],
            orientation: v.orientation,
            white_balance: v.wb,
            as_shot_wb: v.as_shot_wb,
            camera_to_xyz_d50: DMat3::from_cols_array(&v.camera_to_xyz_d50).transpose(),
            daylight_to_xyz_d50: DMat3::from_cols_array(&v.daylight_to_xyz_d50).transpose(),
            as_shot_to_xyz_d50: DMat3::from_cols_array(&v.as_shot_to_xyz_d50).transpose(),
        }
    }
}

/// Diagnostic wall times and execution statistics.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Timings {
    pub sdk_area_seconds: f64,
    pub warp_sdk_seconds: f64,
    pub total_seconds: f64,
    pub sdk_workers: u32,
    pub warp_tile_scratch_bytes: u64,
}

#[repr(C)]
struct NativeOptions {
    max_pixels: u64,
    threads: u32,
    preview_edge: u32,
    wb: [f64; 3],
    cancelled: extern "C" fn(*const c_void) -> c_int,
    cancel_context: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeView {
    rgb: *const f32,
    width: u32,
    height: u32,
    raw_width: u32,
    raw_height: u32,
    active_left: u32,
    active_top: u32,
    crop_left: u32,
    crop_top: u32,
    crop_width: u32,
    crop_height: u32,
    orientation: u32,
    applied: [u32; 3],
    skipped: [u32; 3],
    wb: [f64; 3],
    as_shot_wb: [f64; 3],
    camera_to_xyz_d50: [f64; 9],
    daylight_to_xyz_d50: [f64; 9],
    as_shot_to_xyz_d50: [f64; 9],
    capture: Capture,
    preview: NativePreview,
    retained_bytes: u64,
    timings: Timings,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NativePreview {
    data: *const u8,
    icc: *const u8,
    bytes: u32,
    icc_bytes: u32,
    width: u32,
    height: u32,
    orientation: u32,
    color_space: u32,
    bits: u32,
    big_endian: u32,
}

#[repr(u32)]
enum Operation {
    Inspect,
    Develop,
    CaptureTime,
    Preview,
}

unsafe extern "C" {
    fn antitone_dng_read(
        operation: Operation,
        path: *const c_char,
        options: *const NativeOptions,
        owner: *mut *mut c_void,
        view: *mut NativeView,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
    fn antitone_dng_close(owner: *mut c_void);
}

struct NativeAllocation {
    owner: NonNull<c_void>,
    view: NativeView,
}

impl NativeAllocation {
    fn metadata(path: &Path, operation: Operation, preview_edge: u32) -> Result<Self, Error> {
        let cancel = Cancellation::default();
        let options = Options {
            max_pixels: u32::MAX,
            white_balance: None,
        };
        let (path, mut options) = native_request(path, options, &cancel, 1)?;
        options.preview_edge = preview_edge;
        Self::call(&path, &options, operation)
    }

    fn call(path: &CStr, options: &NativeOptions, operation: Operation) -> Result<Self, Error> {
        let mut owner = std::ptr::null_mut();
        let mut view = std::mem::MaybeUninit::<NativeView>::uninit();
        let mut error = [0 as c_char; 512];
        // The bridge publishes an owner only on complete success.
        let status = unsafe {
            antitone_dng_read(
                operation,
                path.as_ptr(),
                options,
                &mut owner,
                view.as_mut_ptr(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if status != 0 {
            debug_assert!(owner.is_null());
            return Err(if status == 1 {
                Error::Cancelled
            } else {
                Error::Rejected(
                    unsafe { CStr::from_ptr(error.as_ptr()) }
                        .to_string_lossy()
                        .into_owned(),
                )
            });
        }
        Ok(Self {
            owner: NonNull::new(owner)
                .ok_or_else(|| Error::Rejected("missing native owner".into()))?,
            // Successful native completion initializes all fields.
            view: unsafe { view.assume_init() },
        })
    }
}

impl Drop for NativeAllocation {
    fn drop(&mut self) {
        // The completed owner contains no live SDK state.
        unsafe { antitone_dng_close(self.owner.as_ptr()) };
    }
}

/// Reads the original camera-local EXIF field without admitting development.
pub fn read_capture_time(path: &Path) -> Result<[u8; 19], Error> {
    let capture = NativeAllocation::metadata(path, Operation::CaptureTime, 0)?
        .view
        .capture;
    Ok(*capture
        .capture_time
        .first_chunk()
        .expect("fixed EXIF field"))
}

/// A rendered IFD payload, independent of the RAW camera planes and their profile.
pub struct Preview {
    pub data: Vec<u8>,
    pub icc: Option<Vec<u8>>,
    pub dimensions: [u32; 2],
    pub orientation: Option<u32>,
    pub color_space: u32,
    /// Zero for encoded JPEG, otherwise the component depth of interleaved RGB.
    pub bits: u32,
    pub big_endian: bool,
}

impl Preview {
    pub fn read(path: &Path, preferred_edge: u32) -> Result<Option<Self>, Error> {
        let owner = NativeAllocation::metadata(path, Operation::Preview, preferred_edge)?;
        let p = owner.view.preview;
        if p.bytes == 0 {
            return Ok(None);
        }
        // The completed owner lends these bounded, immutable vectors until drop.
        let data = unsafe { std::slice::from_raw_parts(p.data, p.bytes as usize) }.to_vec();
        let icc = (p.icc_bytes != 0)
            .then(|| unsafe { std::slice::from_raw_parts(p.icc, p.icc_bytes as usize) }.to_vec());
        Ok(Some(Self {
            data,
            icc,
            dimensions: [p.width, p.height],
            orientation: (p.orientation != 0).then_some(p.orientation),
            color_space: p.color_space,
            bits: p.bits,
            big_endian: p.big_endian != 0,
        }))
    }
}

/// Immutable completed camera RGB. No live SDK state remains.
pub struct Source {
    allocation: NativeAllocation,
    header: Header,
}

// Native completion leaves immutable plain buffers; reads/destruction need no creator thread.
unsafe impl Send for Source {}
unsafe impl Sync for Source {}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DngSource")
            .field("header", &self.header)
            .finish_non_exhaustive()
    }
}

extern "C" fn cancelled(context: *const c_void) -> c_int {
    // The synchronous call borrows the atomic token and never retains its address.
    c_int::from(unsafe { &*context.cast::<AtomicBool>() }.load(Ordering::Relaxed))
}

fn native_request(
    path: &Path,
    options: Options,
    cancel: &Cancellation,
    threads: u32,
) -> Result<(CString, NativeOptions), Error> {
    let path = CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| Error::Rejected("path contains NUL".into()))?;
    if !(1..=8).contains(&threads)
        || options.max_pixels == 0
        || options
            .white_balance
            .is_some_and(|wb| wb.iter().any(|v| !v.is_finite() || *v <= 0.))
    {
        return Err(Error::Rejected(
            "invalid pixel bound, execution budget or fixed WB".into(),
        ));
    }
    Ok((
        path,
        NativeOptions {
            max_pixels: u64::from(options.max_pixels),
            threads,
            preview_edge: 0,
            wb: options.white_balance.unwrap_or([0.; 3]),
            cancelled,
            cancel_context: Arc::as_ptr(&cancel.0).cast(),
        },
    ))
}

impl Source {
    pub fn develop(path: &Path, options: Options, cancel: &Cancellation) -> Result<Self, Error> {
        Self::develop_with_threads(path, options, cancel, 1)
    }

    /// Bounded synchronous execution (1..8 workers), not another development queue.
    /// Worker count does not affect the completed samples.
    pub fn develop_with_threads(
        path: &Path,
        options: Options,
        cancel: &Cancellation,
        threads: u32,
    ) -> Result<Self, Error> {
        let (path, options) = native_request(path, options, cancel, threads)?;
        Self::call_native(&path, &options)
    }

    fn call_native(path: &CStr, options: &NativeOptions) -> Result<Self, Error> {
        let allocation = NativeAllocation::call(path, options, Operation::Develop)?;
        let v = &allocation.view;
        if v.width == 0 || v.height == 0 || v.raw_width == 0 || v.raw_height == 0 || v.rgb.is_null()
        {
            return Err(Error::Rejected("invalid completed native view".into()));
        }
        let header = Header::from_view(v);
        Ok(Self { allocation, header })
    }

    pub fn header(&self) -> Header {
        self.header
    }
    pub fn dimensions(&self) -> [u32; 2] {
        self.header.dimensions
    }
    pub fn original_dimensions(&self) -> [u32; 2] {
        self.header.original_dimensions
    }
    pub fn active_origin(&self) -> [u32; 2] {
        self.header.active_origin
    }
    /// Unrotated active camera raster, independent of default crop/orientation metadata.
    pub fn camera_rgb(&self) -> &[[f32; 3]] {
        let [w, h] = self.dimensions();
        // Completed vectors stay immutable until this owner is dropped.
        unsafe {
            std::slice::from_raw_parts(self.allocation.view.rgb.cast(), w as usize * h as usize)
        }
    }
    /// [left, top, width, height], relative to the active raster.
    pub fn default_crop(&self) -> [u32; 4] {
        self.header.default_crop
    }
    pub fn tiff_orientation(&self) -> u32 {
        self.header.orientation
    }
    pub fn white_balance(&self) -> [f64; 3] {
        self.header.white_balance
    }
    /// XYZ D50 from this balanced camera basis, without a second application of WB.
    pub fn camera_to_xyz_d50(&self) -> DMat3 {
        self.header.camera_to_xyz_d50
    }
    pub fn opcode_counts(&self) -> ([u32; 3], [u32; 3]) {
        (self.allocation.view.applied, self.allocation.view.skipped)
    }
    /// Explicit owner/vector storage, not SDK peak scratch or allocator/process residency.
    pub fn retained_bytes(&self) -> u64 {
        self.allocation.view.retained_bytes
    }
    pub fn timings(&self) -> Timings {
        self.allocation.view.timings
    }
}

#[cfg(test)]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[cfg(test)]
#[path = "../../../tests/support/dng_opcodes.rs"]
mod dng_opcodes;
#[cfg(test)]
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(test)]
mod tests;
