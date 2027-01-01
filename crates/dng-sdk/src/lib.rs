//! Adobe DNG SDK sensor decoding, metadata inspection and embedded previews.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use antitone_native_logging as _;

mod identify;
pub mod profile;
mod sensor;
pub use identify::declares_dng;
pub use profile::{AsShot, CaptureWhite, Profile};
pub use sensor::{
    Decoded, GainMap, Levels, LinearRgbTags, Opcode, Samples, SensorHeader, Warp, decode, inspect,
};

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
            Self::Cancelled => f.write_str("DNG read cancelled"),
            Self::Rejected(reason) => write!(f, "DNG read rejected: {reason}"),
        }
    }
}
impl std::error::Error for Error {}

/// Declared sensor metadata before SDK linearization.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capture {
    pub make: [c_char; 64],
    /// Camera model or UniqueCameraModel, NUL-terminated within the fixed buffer.
    pub model: [c_char; 64],
    pub capture_time: [u8; 20],
    pub bits_per_sample: u32,
    /// Row-major 2×2 RGB indices at the active origin, or all zero for LinearRaw.
    pub cfa: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct NativeSlice<T> {
    data: *const T,
    count: usize,
}

impl<T> NativeSlice<T> {
    /// # Safety
    /// The completed native allocation owning this vector must outlive the returned slice.
    pub(crate) unsafe fn as_slice(&self) -> &[T] {
        if self.count == 0 {
            &[]
        } else {
            // The bridge publishes the initialized elements of one immutable vector.
            unsafe { std::slice::from_raw_parts(self.data, self.count) }
        }
    }
}

#[repr(C)]
struct NativeOptions {
    max_pixels: u32,
    preview_edge: u32,
    cancelled: extern "C" fn(*const c_void) -> c_int,
    cancel_context: *const c_void,
    allocate_samples: Option<extern "C" fn(*mut c_void, usize, u32) -> *mut u16>,
    sample_context: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NativeView {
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
    capture: Capture,
    preview: NativePreview,
    sensor: *const sensor::NativeSensor,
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
    CaptureTime,
    Preview,
    InspectSensor,
    Decode,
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
        let (path, mut options) = native_request(path, u32::MAX, &cancel)?;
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

/// Read the original camera-local EXIF field without requiring a supported sensor.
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

extern "C" fn cancelled(context: *const c_void) -> c_int {
    // The synchronous call borrows the atomic token and never retains its address.
    c_int::from(unsafe { &*context.cast::<AtomicBool>() }.load(Ordering::Relaxed))
}

fn native_request(
    path: &Path,
    max_pixels: u32,
    cancel: &Cancellation,
) -> Result<(CString, NativeOptions), Error> {
    let path = CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| Error::Rejected("path contains NUL".into()))?;
    if max_pixels == 0 {
        return Err(Error::Rejected("invalid pixel bound".into()));
    }
    Ok((
        path,
        NativeOptions {
            max_pixels,
            preview_edge: 0,
            cancelled,
            cancel_context: Arc::as_ptr(&cancel.0).cast(),
            allocate_samples: None,
            sample_context: std::ptr::null_mut(),
        },
    ))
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
