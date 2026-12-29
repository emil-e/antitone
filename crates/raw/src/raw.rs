use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::NonNull;

use crate::Error;
use crate::Rect;
use crate::lens::EmbeddedLensGeometry;

pub mod capture;
mod nikon;
mod optics;
mod panasonic;
mod sony;
use optics::EmbeddedOptics;

#[repr(C)]
struct Metadata {
    make: [c_char; 64],
    model: [c_char; 64],
    decoder: [c_char; 128],
    width: u32,
    height: u32,
    left_margin: u32,
    top_margin: u32,
    inset_left: u32,
    inset_top: u32,
    inset_width: u32,
    inset_height: u32,
    flip: i32,
    filters: u32,
    raw_bps: u32,
    as_shot_wb_applied: u32,
    cam_mul: [f64; 3],
    daylight_mul: [f64; 3],
    rgb_cam: [f64; 9],
    capture_time: [u8; 20],
}

impl Metadata {
    fn make(&self) -> String {
        ffi_string(&self.make)
    }

    fn model(&self) -> String {
        ffi_string(&self.model)
    }

    fn native_image_area(&self) -> Result<Rect, Error> {
        // LibRaw can report crop dimensions with 0xffff for an unknown origin.
        // Without a position, retain its decoded raster rather than inventing a crop.
        let unknown_origin =
            self.inset_left == u32::from(u16::MAX) || self.inset_top == u32::from(u16::MAX);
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

fn libraw_flip_from_tiff(orientation: u32) -> Result<i32, Error> {
    if !(1..=8).contains(&orientation) {
        return Err(Error::Raw("invalid TIFF orientation tag".into()));
    }
    Ok([0, 1, 3, 2, 4, 6, 7, 5][orientation as usize - 1])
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
        metadata: *mut Metadata,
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
    fn antitone_raw_close(handle: *mut c_void);
}

#[cfg(feature = "dng-sdk")]
fn declares_dng(path: &Path) -> Result<bool, Error> {
    antitone_dng_sdk::declares_dng(path).map_err(|e| Error::Raw(format!("open: {e}")))
}

/// Read Exif DateTimeOriginal from the RAW container, without unpacking the sensor.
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

/// The native decoder is worker-local. Only copies of its metadata and samples
/// can outlive it or cross the worker boundary.
struct LibRawHandle {
    ptr: NonNull<c_void>,
    metadata: Metadata,
    optics: Option<EmbeddedOptics>,
}

impl LibRawHandle {
    fn open(source_path: &Path) -> Result<Self, Error> {
        let path = native_path(source_path)?;
        let mut metadata = std::mem::MaybeUninit::<Metadata>::zeroed();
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
        let mut decoder = Self {
            ptr: NonNull::new(handle).ok_or_else(|| native_error("open", &error))?,
            // A non-null handle guarantees that the bridge filled the metadata.
            metadata: unsafe { metadata.assume_init() },
            optics: None,
        };
        if capture.panicked {
            return Err(Error::Raw("embedded optics capture panicked".into()));
        }
        // Both queries read the live decoder without retaining its pointer.
        if unsafe { antitone_raw_is_dng(handle) } != 0 {
            #[cfg(feature = "dng-sdk")]
            return Err(Error::Raw(
                "DNG has no DNGVersion declaration in IFD0".into(),
            ));
        } else {
            let offset = unsafe { antitone_raw_data_offset(handle) };
            decoder.optics = capture.resolve(&decoder.metadata.make(), offset);
        }
        Ok(decoder)
    }

    fn lens_geometry(&self) -> Result<Option<EmbeddedLensGeometry>, Error> {
        let sony = match &self.optics {
            Some(EmbeddedOptics::Nikon(nikon)) => return nikon.geometry(&self.metadata),
            Some(EmbeddedOptics::Panasonic(panasonic)) => {
                return panasonic.geometry(&self.metadata).map(Some);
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
        EmbeddedLensGeometry::new(profile, self.metadata.native_image_area()?).map(Some)
    }

    fn thumbnail(&mut self, preferred_edge: u32) -> Result<Option<EmbeddedThumbnail>, Error> {
        let handle = self.ptr.as_ptr();
        let mut thumbnail = std::mem::MaybeUninit::<NativeThumbnail>::zeroed();
        let mut error = [0; 512];
        // Only a bounded embedded JPEG/RGB8 payload is extracted; the sensor stays untouched.
        let code = unsafe {
            antitone_raw_thumbnail(
                handle,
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

    fn unpack(&mut self, threads: c_int) -> Result<(), Error> {
        let handle = self.ptr.as_ptr();
        let mut error = [0; 512];
        // This uniquely owned handle decodes once into LibRaw's private storage.
        let code = unsafe { antitone_raw_unpack(handle, threads, error.as_mut_ptr(), error.len()) };
        if code != 0 {
            return Err(native_error("unpack", &error));
        }
        // Both diagnostic values belong to this still-live, uniquely owned decoder.
        let backend = unsafe { CStr::from_ptr(antitone_raw_unpack_backend(handle)) };
        let status = unsafe { antitone_raw_unpack_status(handle) };
        log::debug!(
            "RAW unpack backend={} rawspeed_status={status} decoder={} bits={}",
            backend.to_string_lossy(),
            ffi_string(&self.metadata.decoder),
            self.metadata.raw_bps
        );
        Ok(())
    }
}

impl Drop for LibRawHandle {
    fn drop(&mut self) {
        // This is the handle's sole owner; all image borrows end before drop.
        unsafe { antitone_raw_close(self.ptr.as_ptr()) };
    }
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
        let mut m: Metadata = unsafe { std::mem::zeroed() };
        m.width = 8704;
        m.height = 6144;
        m.inset_left = 12;
        m.inset_top = 12;
        m.inset_width = 8640;
        m.inset_height = 5760;
        m
    }

    fn mosaic(capture: &capture::Capture) -> &[u16] {
        let capture::Samples::Mosaic { sites, .. } = capture.samples() else {
            panic!("expected mosaic");
        };
        sites
    }

    #[test]
    fn embedded_preview_keeps_the_authored_sensor_sites_unchanged() {
        let root = workspace_root().join("tests/fixtures/raw");
        let path = root.join("preview.dng");
        let original = std::fs::read(&path).unwrap();
        let (header, thumbnail) = capture::embedded_thumbnail(&path, 256).unwrap();
        let thumbnail = thumbnail.unwrap();
        assert_eq!((thumbnail.flip, thumbnail.color_space), (6, 1));
        assert_eq!(header.geometry, capture::inspect(&path).unwrap().geometry);
        assert_eq!(
            mosaic(&capture::decode(&path).unwrap()),
            mosaic(&capture::decode(&root.join("patches.dng")).unwrap())
        );
        assert_eq!(
            capture::embedded_thumbnail(&path, 256)
                .unwrap()
                .1
                .unwrap()
                .data,
            thumbnail.data
        );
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

            let (_, thumbnail) = capture::embedded_thumbnail(&path, preferred_edge).unwrap();
            let image = image::load_from_memory(&thumbnail.unwrap().data).unwrap();
            assert_eq!([image.width(), image.height()], expected);
        }
    }

    #[test]
    fn bridge_layout_matches_native_static_assertions() {
        assert_eq!(size_of::<Metadata>(), 448);
        assert_eq!(size_of::<optics::NativeTag>(), 40);
        assert_eq!(size_of::<NativeThumbnail>(), 32);
    }

    #[test]
    #[ignore = "read-only local Sony RAW"]
    fn embedded_jpeg_preserves_the_original_sony_sensor_sites() {
        let path = workspace_root().join("samples/DSC04378.ARW");
        let before = capture::decode(&path).unwrap();
        let (header, jpeg) = capture::embedded_thumbnail(&path, 256).unwrap();
        assert!(jpeg.unwrap().data.starts_with(&[0xff, 0xd8]));
        assert_eq!(header.geometry, before.header().geometry);
        assert_eq!(mosaic(&before), mosaic(&capture::decode(&path).unwrap()));
    }

    #[test]
    fn metadata_inset_is_not_a_user_crop_and_invalid_geometry_is_rejected() {
        let mut m = metadata_fixture();
        assert_eq!(
            m.native_image_area().unwrap(),
            Rect {
                x: 12,
                y: 12,
                width: 8640,
                height: 5760
            }
        );
        m.left_margin = 4;
        assert_eq!(m.native_image_area().unwrap().x, 8);
        m.inset_left = 0;
        assert!(m.native_image_area().is_err());
        m.inset_width = 0;
        m.inset_height = 0;
        assert_eq!(
            m.native_image_area().unwrap(),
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
    #[ignore = "read-only local Canon/Nikon/Olympus/Panasonic RAW samples"]
    fn vendor_samples_retain_camera_facts_and_repeatable_sensor_codes() {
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

            let decoder = LibRawHandle::open(&local).unwrap();
            assert_eq!(decoder.metadata.raw_bps, bps, "{path}");
            assert!(!matches!(decoder.optics, Some(EmbeddedOptics::Sony(_))));
            drop(decoder);

            let header = capture::inspect(&local).unwrap();
            assert_eq!(header.make, make, "{path}");
            assert_eq!(header.model, model, "{path}");
            let wb = header.colour.capture_balance().unwrap();
            assert!(wb.iter().all(|v| v.is_finite() && *v > 0.), "{path}");
            let sample = || {
                let capture = capture::decode(&local).unwrap();
                assert_eq!(capture.header().geometry, header.geometry);
                let capture::Samples::Mosaic { sites, pattern } = capture.samples() else {
                    panic!("expected mosaic in {path}");
                };
                assert_eq!(pattern.period(), 2);
                let [width, height] = header.geometry.raster;
                assert_eq!(sites.len(), width as usize * height as usize);
                let area = header.geometry.crop;
                [
                    (area.x, area.y),
                    (area.x + area.width / 2, area.y + area.height / 2),
                    (area.x + area.width - 1, area.y + area.height - 1),
                ]
                .map(|(x, y)| sites[(y * width + x) as usize])
            };
            assert_eq!(sample(), sample(), "{path}");
        }
    }

    #[test]
    fn missing_and_unrecognized_inputs_keep_useful_open_diagnostics() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-a-source-file.dng");
        let missing = capture::inspect(&path).err().unwrap().to_string();
        assert!(missing.contains("open: "), "{missing}");

        std::fs::write(&path, [0; 4096]).unwrap();
        let native = LibRawHandle::open(&path).err().unwrap().to_string();
        let ordinary = capture::inspect(&path).err().unwrap().to_string();
        assert_eq!(ordinary, native);
    }
}
