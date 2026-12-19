use super::*;
use crate::raw::{Decoder, RawFile};

fn libraw_handle(raw: &RawFile) -> *mut c_void {
    match &raw.decoder {
        Decoder::LibRaw(handle) => handle.0.as_ptr(),
        #[cfg(feature = "dng-sdk")]
        Decoder::Dng(_) => panic!("expected LibRaw Bayer fixture"),
    }
}

unsafe extern "C" fn reject(
    context: *mut c_void,
    image: *mut u16,
    width: u32,
    height: u32,
    pattern: *const u8,
) -> c_int {
    // Keep assertions about the prepared Bayer image inside the unwind boundary.
    match catch_unwind(AssertUnwindSafe(|| {
        assert_eq!([width, height], [64, 64]);
        assert!(!image.is_null());
        // SAFETY: this descriptor owns its counter and the bridge lends four CFA bytes.
        unsafe {
            assert_eq!(*pattern.cast::<[u8; 4]>(), [0, 1, 1, 2]);
            *context.cast::<usize>() += 1;
        }
    })) {
        Ok(()) => 1,
        Err(_) => 2,
    }
}

unsafe extern "C" fn replace(
    _context: *mut c_void,
    image: *mut u16,
    width: u32,
    height: u32,
    _pattern: *const u8,
) -> c_int {
    // Distinct missing-channel values cannot survive a second CFA interpolation.
    let image = unsafe {
        std::slice::from_raw_parts_mut(image.cast::<[u16; 4]>(), width as usize * height as usize)
    };
    for (i, pixel) in image.iter_mut().enumerate() {
        let x = i % width as usize;
        *pixel = [if x.is_multiple_of(2) { 999 } else { 111 }, 222, 333, 444];
    }
    0
}

#[test]
fn native_success_consumes_replacement_without_running_cpu_demosaic_again() {
    let file = crate::raw::sony_fixture::source_with_pixels(|_, _| 1024);
    let mut raw = RawFile::open(file.path()).unwrap();
    raw.ensure_unpacked().unwrap();
    let callback = NativeDemosaicer {
        context: std::ptr::null_mut(),
        run: replace,
    };
    let mut error = [0; 512];
    let mut view = std::mem::MaybeUninit::<NativeView>::zeroed();
    let status = unsafe {
        antitone_raw_develop(
            libraw_handle(&raw),
            [1.; 4].as_ptr(),
            0,
            2,
            &callback,
            0,
            view.as_mut_ptr(),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    assert_eq!(status, 0);
    let view = unsafe { view.assume_init() };
    assert_eq!(view.custom_demosaic, 1);
    assert!(view.rgb.is_null());
    let pixels = unsafe {
        std::slice::from_raw_parts(
            view.pixels.cast::<[u16; 4]>(),
            view.width as usize * view.height as usize,
        )
    };
    for (i, pixel) in pixels.iter().enumerate() {
        let x = i % view.width as usize;
        assert_eq!(
            *pixel,
            [if x.is_multiple_of(2) { 999 } else { 111 }, 222, 333, 444]
        );
    }
    assert!(raw.develop_camera([1.; 4]).is_err());
    assert!(raw.camera_image().is_err());
}

#[test]
fn native_callback_failure_aborts_and_clears_the_borrow_before_retry() {
    let file = crate::raw::sony_fixture::source_with_pixels(|x, y| {
        512 + [837, 537, 537, 133][((y % 2) * 2 + x % 2) as usize]
    });
    let mut raw = RawFile::open(file.path()).unwrap();
    raw.ensure_unpacked().unwrap();
    let mut count = 0usize;
    let callback = NativeDemosaicer {
        context: std::ptr::from_mut(&mut count).cast(),
        run: reject,
    };
    let mut error = [0; 512];
    let mut view = std::mem::MaybeUninit::<NativeView>::zeroed();
    // SAFETY: raw, callback/counter and output storage outlive this synchronous call.
    let status = unsafe {
        antitone_raw_develop(
            libraw_handle(&raw),
            [1.; 4].as_ptr(),
            0,
            2,
            &callback,
            0,
            view.as_mut_ptr(),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    assert_ne!(status, 0);
    assert_eq!(count, 1);
    assert!(crate::raw::ffi_string(&error).contains("GPU Bayer demosaicing failed"));
    assert!(unsafe { view.assume_init() }.pixels.is_null());

    let retried = raw.develop_fixture([1.; 4]).unwrap();
    let mut fresh = RawFile::open(file.path()).unwrap();
    let expected = fresh.develop_fixture([1.; 4]).unwrap();
    let area = crate::Rect::from([0, 0, 64, 64]);
    assert_eq!(
        retried.read_codes(area).unwrap(),
        expected.read_codes(area).unwrap()
    );
    assert_eq!(
        raw.demosaic_backend(),
        Some(crate::raw::DemosaicBackend::GpuDht)
    );
    assert_eq!(count, 1);
}
