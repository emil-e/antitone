use super::{Error, NativeView, native_error};
use std::ffi::{c_char, c_int, c_void};
#[cfg(feature = "gpu")]
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

#[cfg(feature = "gpu")]
mod gpu;
#[cfg(feature = "gpu")]
pub use gpu::Demosaicer;

#[derive(Clone, Default)]
pub enum Bayer {
    #[default]
    Unavailable,
    #[cfg(feature = "gpu")]
    Gpu(Arc<Demosaicer>),
    /// A one-shot tool requests a device only if LibRaw actually lends a mosaic.
    #[cfg(feature = "gpu")]
    Standalone,
    #[cfg(all(not(feature = "gpu"), any(test, feature = "test-fixtures")))]
    LibRawReference,
}

impl Bayer {
    /// GPU suites exercise the photographic algorithm. Hardware-independent
    /// fixtures can still exercise native development around LibRaw's reference.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn fixture() -> Self {
        #[cfg(feature = "gpu")]
        {
            static GPU: std::sync::OnceLock<Arc<Demosaicer>> = std::sync::OnceLock::new();
            Self::Gpu(
                GPU.get_or_init(|| Demosaicer::standalone().unwrap().into())
                    .clone(),
            )
        }
        #[cfg(not(feature = "gpu"))]
        Self::LibRawReference
    }
}

#[repr(C)]
struct NativeDemosaicer {
    context: *mut c_void,
    run: unsafe extern "C" fn(*mut c_void, *mut u16, u32, u32, *const u8) -> c_int,
}

unsafe extern "C" {
    fn antitone_raw_develop(
        handle: *mut c_void,
        wb: *const f64,
        output_color: c_int,
        threads: c_int,
        demosaicer: *const NativeDemosaicer,
        libraw_reference: c_int,
        view: *mut NativeView,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
}

#[cfg(feature = "gpu")]
struct Callback<'a> {
    bayer: &'a Bayer,
    error: Option<String>,
}

/// The native bridge clears its callback before returning, including on C++ exceptions.
/// Neither the callback's context nor its prepared-image borrow can escape this call.
pub(super) unsafe fn develop(
    handle: std::ptr::NonNull<c_void>,
    bayer: &Bayer,
    wb: &[f64; 4],
    output_color: c_int,
    threads: c_int,
) -> Result<NativeView, Error> {
    #[cfg(feature = "gpu")]
    let mut context = None;
    let (callback, reference) = match bayer {
        Bayer::Unavailable => (None, false),
        #[cfg(all(not(feature = "gpu"), any(test, feature = "test-fixtures")))]
        Bayer::LibRawReference => (None, true),
        #[cfg(feature = "gpu")]
        Bayer::Gpu(_) | Bayer::Standalone => {
            let borrow = context.insert(Callback { bayer, error: None });
            let callback = NativeDemosaicer {
                context: std::ptr::from_mut(borrow).cast(),
                run,
            };
            (Some(callback), false)
        }
    };
    let mut view = std::mem::MaybeUninit::<NativeView>::zeroed();
    let mut error = [0; 512];
    // SAFETY: all borrows outlive the synchronous call. The native image remains
    // valid until the next mutable operation on the decoder or its destruction.
    let code = unsafe {
        antitone_raw_develop(
            handle.as_ptr(),
            wb.as_ptr(),
            output_color,
            threads,
            callback
                .as_ref()
                .map_or(std::ptr::null(), std::ptr::from_ref),
            reference.into(),
            view.as_mut_ptr(),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    if code != 0 {
        #[cfg(feature = "gpu")]
        if let Some(reason) = context.and_then(|context| context.error) {
            return Err(Error::Raw(format!(
                "GPU Bayer demosaicing failed: {reason}"
            )));
        }
        return Err(native_error("develop", &error));
    }
    Ok(unsafe { view.assume_init() })
}

#[cfg(all(test, feature = "gpu"))]
mod tests;

#[cfg(feature = "gpu")]
unsafe extern "C" fn run(
    context: *mut c_void,
    image: *mut u16,
    width: u32,
    height: u32,
    pattern: *const u8,
) -> c_int {
    // SAFETY: develop exclusively lends its stack context for this callback.
    let context = unsafe { &mut *context.cast::<Callback<'_>>() };
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        if image.is_null() || pattern.is_null() {
            return Err("missing demosaic borrow".into());
        }
        let count = (width as usize)
            .checked_mul(height as usize)
            .filter(|&n| n > 0 && n <= isize::MAX as usize / 8)
            .ok_or("invalid demosaic borrow size")?;
        if !(image as usize).is_multiple_of(align_of::<u16>()) {
            return Err("unaligned prepared image".into());
        }
        // SAFETY: the bridge lends one contiguous RGBG16 raster and four CFA bytes only
        // during this callback.
        let (image, pattern) = unsafe {
            (
                std::slice::from_raw_parts_mut(image.cast::<[u16; 4]>(), count),
                *pattern.cast::<[u8; 4]>(),
            )
        };
        let started = std::time::Instant::now();
        let standalone;
        let gpu = match context.bayer {
            Bayer::Gpu(gpu) => gpu.as_ref(),
            Bayer::Standalone => {
                standalone = Demosaicer::standalone()?;
                &standalone
            }
            Bayer::Unavailable => return Err("missing Bayer device".into()),
        };
        gpu.demosaic(image, width, height, pattern)?;
        log::debug!(width, height, seconds = started.elapsed().as_secs_f64();
            "gpu_bayer_demosaic");
        Ok(())
    }));
    context.error = match result {
        Ok(Ok(())) => return 0,
        Ok(Err(reason)) => Some(reason),
        Err(_) => Some("demosaicer panicked".into()),
    };
    -1
}
