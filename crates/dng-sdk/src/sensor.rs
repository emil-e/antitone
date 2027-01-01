//! The decoded Stage 1 raster and numerical inputs to camera development.

use std::ffi::c_void;
use std::path::Path;

use crate::profile::NativeProfile;
use crate::{
    Cancellation, Capture, Error, NativeAllocation, NativeSlice, Operation, Profile, native_request,
};

#[derive(Debug)]
pub struct Decoded {
    pub header: SensorHeader,
    pub samples: Samples,
}

/// Original raster in row-major file order, including any inactive margins.
/// Integer codes are widened without scaling or applying the response table.
#[derive(Debug, PartialEq)]
pub enum Samples {
    Mosaic(Box<[u16]>),
    CameraRgb(Box<[[u16; 3]]>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensorHeader {
    pub capture: Capture,
    /// Width and height of the unrotated active raster.
    pub dimensions: [u32; 2],
    pub original_dimensions: [u32; 2],
    pub active_origin: [u32; 2],
    /// Left, top, width, height relative to the active raster.
    pub default_crop: [u32; 4],
    pub orientation: u32,
    pub levels: Levels,
    /// Ordered lists 1 (original raster), 2 (active raster), and 3 (active RGB).
    pub opcodes: [Vec<Opcode>; 3],
    pub profile: Profile,
    pub linear_tags: Option<LinearRgbTags>,
}

/// Original declarations for a 16-bit LinearRaw SubIFD with a single matrix.
/// The preview ICC belongs to the reduced RGB IFDs, not the measurement raster.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearRgbTags {
    /// Row-major signed rationals, before SDK normalization or rounding.
    pub matrix: [[i32; 2]; 9],
    pub version: u32,
    pub software: String,
    pub unique_model: String,
    pub page_name: String,
    pub preview_depth: u32,
    /// Populated only for 16-bit previews whose embedded profiles all agree.
    pub preview_icc: Box<[u8]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Levels {
    /// Width, height of the repeating tile at the active origin.
    pub repeat: [u32; 2],
    /// Row-major black tile, with one entry per stored plane at each site.
    pub black: Vec<f64>,
    pub white: Vec<f64>,
    /// Fraction of the linear range beyond which colour is unreliable. Defaults to 1.
    pub linear_response_limit: f64,
    /// Add to the tile by active column and row respectively. Empty means zero.
    pub delta_h: Vec<f64>,
    pub delta_v: Vec<f64>,
    /// LinearizationTable indexed by stored code. Empty means identity.
    pub table: Vec<u16>,
}

/// Points are [x, y]; rectangles are [left, top, right, bottom], upper bounds exclusive.
#[derive(Debug, Clone, PartialEq)]
pub enum Opcode {
    GainMap(GainMap),
    BadPixel {
        marker: u16,
        phase: u32,
    },
    BadPixels {
        phase: u32,
        points: Vec<[u32; 2]>,
        rectangles: Vec<[u32; 4]>,
    },
    Warp(Warp),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GainMap {
    /// Overhanging areas and plane intervals are restricted to their effective targets,
    /// preserving the declared pitch phase. Maps with no targets are omitted.
    pub area: [u32; 4],
    pub pitch: [u32; 2],
    pub plane: u32,
    pub planes: u32,
    pub size: [u32; 2],
    pub map_planes: u32,
    pub spacing: [f64; 2],
    pub origin: [f64; 2],
    /// Row-major grid with interleaved map planes. An image plane indexes the
    /// corresponding absolute map plane, clamped to the last available plane.
    pub values: Vec<f32>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Warp {
    /// WarpRectilinear: four radial and two tangential terms per RGB channel.
    /// A shared set of coefficients is repeated across channels.
    pub coefficients: [[f64; 6]; 3],
    pub center: [f64; 2],
}

/// Read the same sensor metadata and opcodes as [`decode`] without reading the raster.
pub fn inspect(path: &Path, max_pixels: u32, cancel: &Cancellation) -> Result<SensorHeader, Error> {
    let (path, options) = native_request(path, max_pixels, cancel)?;
    NativeAllocation::call(&path, &options, Operation::InspectSensor)?.sensor_header()
}

/// Decode integer Bayer or three-plane LinearRaw, without applying photographic stages.
/// The pixel bound covers the original raster, not SDK metadata or scratch storage.
pub fn decode(path: &Path, max_pixels: u32, cancel: &Cancellation) -> Result<Decoded, Error> {
    let (path, mut options) = native_request(path, max_pixels, cancel)?;
    let mut samples: Option<Samples> = None;
    options.allocate_samples = Some(allocate_samples);
    options.sample_context = std::ptr::from_mut(&mut samples).cast();
    let result = NativeAllocation::call(&path, &options, Operation::Decode)?;
    Ok(Decoded {
        header: result.sensor_header()?,
        samples: samples.ok_or_else(|| Error::Rejected("missing sensor samples".into()))?,
    })
}

extern "C" fn allocate_samples(context: *mut c_void, pixels: usize, planes: u32) -> *mut u16 {
    fn buffer<T: Default + Clone>(len: usize) -> Option<Box<[T]>> {
        let mut values = Vec::new();
        values.try_reserve_exact(len).ok()?;
        values.resize(len, T::default());
        Some(values.into_boxed_slice())
    }

    // The synchronous decoder exclusively borrows this slot and writes exactly
    // pixels * planes u16s before returning success. No pointer remains in the view.
    let slot = unsafe { &mut *context.cast::<Option<Samples>>() };
    *slot = match planes {
        1 => buffer(pixels).map(Samples::Mosaic),
        3 => buffer(pixels).map(Samples::CameraRgb),
        _ => None,
    };
    match slot {
        Some(Samples::Mosaic(sites)) => sites.as_mut_ptr(),
        Some(Samples::CameraRgb(rgb)) => rgb.as_mut_ptr().cast(),
        None => std::ptr::null_mut(),
    }
}

#[repr(C)]
pub(super) struct NativeSensor {
    profile: NativeProfile,
    repeat: [u32; 2],
    linear_response_limit: f64,
    black: NativeSlice<f64>,
    white: NativeSlice<f64>,
    delta_h: NativeSlice<f64>,
    delta_v: NativeSlice<f64>,
    table: NativeSlice<u16>,
    lists: [NativeSlice<NativeOpcode>; 3],
    linear_tags: NativeLinearTags,
}

#[repr(C)]
struct NativeLinearTags {
    matrix: [[i32; 2]; 9],
    version: u32,
    preview_depth: u32,
    software: [u8; 128],
    unique_model: [u8; 128],
    page_name: [u8; 32],
    preview_icc: NativeSlice<u8>,
}

impl NativeLinearTags {
    // The completed native allocation owns the optional preview ICC.
    unsafe fn to_tags(&self) -> Option<LinearRgbTags> {
        if self.preview_depth == 0 {
            return None;
        }
        let text = |b: &[u8]| {
            Some(
                std::ffi::CStr::from_bytes_until_nul(b)
                    .ok()?
                    .to_str()
                    .ok()?
                    .trim()
                    .to_owned(),
            )
        };
        Some(LinearRgbTags {
            matrix: self.matrix,
            version: self.version,
            software: text(&self.software)?,
            unique_model: text(&self.unique_model)?,
            page_name: text(&self.page_name)?,
            preview_depth: self.preview_depth,
            preview_icc: unsafe { self.preview_icc.as_slice() }.into(),
        })
    }
}

#[repr(C)]
struct NativeOpcode {
    id: u32,
    marker: u32,
    phase: u32,
    points: NativeSlice<[u32; 2]>,
    rectangles: NativeSlice<[u32; 4]>,
    gain: NativeGainMap,
    warp: Warp,
}

#[repr(C)]
struct NativeGainMap {
    area: [u32; 4],
    pitch: [u32; 2],
    plane: u32,
    planes: u32,
    size: [u32; 2],
    map_planes: u32,
    spacing: [f64; 2],
    origin: [f64; 2],
    values: NativeSlice<f32>,
}

impl NativeAllocation {
    fn sensor_header(&self) -> Result<SensorHeader, Error> {
        let v = &self.view;
        // SensorStorage owns every borrowed vector until this allocation drops.
        let sensor = unsafe { v.sensor.as_ref() }
            .ok_or_else(|| Error::Rejected("missing sensor metadata".into()))?;
        let levels = unsafe {
            Levels {
                repeat: sensor.repeat,
                black: sensor.black.as_slice().to_vec(),
                white: sensor.white.as_slice().to_vec(),
                linear_response_limit: sensor.linear_response_limit,
                delta_h: sensor.delta_h.as_slice().to_vec(),
                delta_v: sensor.delta_v.as_slice().to_vec(),
                table: sensor.table.as_slice().to_vec(),
            }
        };
        let mut opcodes: [Vec<Opcode>; 3] = Default::default();
        for (out, native) in opcodes.iter_mut().zip(&sensor.lists) {
            for op in unsafe { native.as_slice() } {
                out.push(unsafe { op.to_opcode()? });
            }
        }
        Ok(SensorHeader {
            capture: v.capture,
            dimensions: [v.width, v.height],
            original_dimensions: [v.raw_width, v.raw_height],
            active_origin: [v.active_left, v.active_top],
            default_crop: [v.crop_left, v.crop_top, v.crop_width, v.crop_height],
            orientation: v.orientation,
            levels,
            opcodes,
            profile: unsafe { sensor.profile.to_profile()? },
            linear_tags: unsafe { sensor.linear_tags.to_tags() },
        })
    }
}

impl NativeOpcode {
    // The native allocation backing the opcode and its data must still be alive.
    unsafe fn to_opcode(&self) -> Result<Opcode, Error> {
        Ok(match self.id {
            1 => Opcode::Warp(self.warp),
            4 => Opcode::BadPixel {
                marker: self.marker as u16,
                phase: self.phase,
            },
            5 => Opcode::BadPixels {
                phase: self.phase,
                points: unsafe { self.points.as_slice() }.to_vec(),
                rectangles: unsafe { self.rectangles.as_slice() }.to_vec(),
            },
            9 => Opcode::GainMap(GainMap {
                area: self.gain.area,
                pitch: self.gain.pitch,
                plane: self.gain.plane,
                planes: self.gain.planes,
                size: self.gain.size,
                map_planes: self.gain.map_planes,
                spacing: self.gain.spacing,
                origin: self.gain.origin,
                values: unsafe { self.gain.values.as_slice() }.to_vec(),
            }),
            _ => return Err(Error::Rejected("unexpected sensor opcode".into())),
        })
    }
}
