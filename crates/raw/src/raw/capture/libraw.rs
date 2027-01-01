use std::ffi::{c_char, c_int, c_void};

use super::*;
use crate::raw::{LibRawHandle, native_error};

#[repr(C)]
struct Sensor {
    black: [u32; 4],
    white: [u32; 4],
    linear_max: [u32; 4],
    period: u32,
    cfa: [u8; 36],
    rows: u32,
    columns: u32,
    residual: *const u32,
}

const _: () = assert!(size_of::<Sensor>() == 104);

unsafe extern "C" {
    fn antitone_raw_capture(
        handle: *mut c_void,
        threads: c_int,
        samples: *mut u16,
        count: usize,
        sensor: *mut Sensor,
        error: *mut c_char,
        size: usize,
    ) -> c_int;
}

fn gains(rgb: [f64; 3]) -> Option<[f64; 3]> {
    rgb.iter()
        .all(|v| v.is_finite() && *v > 0.)
        .then(|| green_relative(rgb))
}

pub(super) fn header(decoder: &LibRawHandle) -> Result<Header, Error> {
    let metadata = &decoder.metadata;
    let exif_orientation = *[1, 2, 4, 3, 5, 8, 6, 7]
        .get(metadata.flip as usize)
        .ok_or_else(|| Error::Raw("invalid capture orientation".into()))?;
    let mut corrections = Corrections::default();
    if let Some(lens) = decoder.lens_geometry()? {
        corrections.reconstructed.push(Correction::Radial(lens));
    }
    let raster = [metadata.width, metadata.height];
    Ok(Header {
        make: metadata.make(),
        model: metadata.model(),
        date_time_original: *metadata
            .capture_time
            .first_chunk()
            .expect("fixed EXIF timestamp storage"),
        geometry: Geometry {
            raster,
            active: Rect::from([0, 0, raster[0], raster[1]]).validate()?,
            crop: metadata.native_image_area()?,
            exif_orientation,
        },
        acquisition: Acquisition::default(),
        colour: Colour::Matrix {
            to_linear_srgb: DMat3::from_cols_array(&metadata.rgb_cam),
            daylight: gains(metadata.daylight_mul),
            as_shot: gains(metadata.cam_mul),
        },
        corrections,
    })
}

pub(super) fn inspect(path: &Path) -> Result<Header, Error> {
    header(&LibRawHandle::open(path)?)
}

/// Concurrent decoders split one native budget; leave two CPUs for other work.
fn shared_threads(cpus: usize, share: usize) -> c_int {
    (cpus.saturating_sub(2).min(8) / share.max(1)).max(1) as c_int
}

pub(super) fn decode(path: &Path, share: usize) -> Result<Capture, Error> {
    let mut decoder = LibRawHandle::open(path)?;
    let header = header(&decoder)?;
    let threads = shared_threads(
        std::thread::available_parallelism().map_or(1, usize::from),
        share,
    );
    decoder.unpack(threads)?;

    let metadata = &decoder.metadata;
    let pixels = metadata.width as usize * metadata.height as usize;
    let rgb = metadata.filters == 0;
    let applied = (metadata.as_shot_wb_applied != 0).then(|| green_relative(metadata.cam_mul));
    let mut read = |output: &mut [u16]| read_sensor(&mut decoder, threads, output, applied);
    let (samples, calibration) = if rgb {
        let mut rgb = vec![[0; 3]; pixels].into_boxed_slice();
        let (_, calibration) = read(rgb.as_flattened_mut())?;
        (Samples::CameraRgb(rgb), calibration)
    } else {
        let mut sites = vec![0; pixels].into_boxed_slice();
        let (pattern, calibration) = read(&mut sites)?;
        let pattern = pattern.ok_or_else(|| Error::Raw("missing mosaic pattern".into()))?;
        (Samples::Mosaic { sites, pattern }, calibration)
    };
    Ok(Capture {
        header,
        samples,
        calibration,
    })
}

fn read_sensor(
    decoder: &mut LibRawHandle,
    threads: c_int,
    samples: &mut [u16],
    applied_balance: Option<[f64; 3]>,
) -> Result<(Option<ColourFilterArray>, Calibration), Error> {
    let mut error = [0; 512];
    let mut sensor = std::mem::MaybeUninit::uninit();
    // The bridge checks the sample count and fills both outputs synchronously. No pointer
    // to the caller's storage survives the call or the decoder's destruction.
    let code = unsafe {
        antitone_raw_capture(
            decoder.ptr.as_ptr(),
            threads,
            samples.as_mut_ptr(),
            samples.len(),
            sensor.as_mut_ptr(),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    if code != 0 {
        return Err(native_error("capture", &error));
    }
    // Success initializes the complete sensor description.
    let sensor = unsafe { sensor.assume_init() };
    let pattern = match sensor.period {
        0 => None,
        2 => Some(ColourFilterArray::new(2, &sensor.cfa[..4])?),
        6 => Some(ColourFilterArray::new(6, &sensor.cfa)?),
        _ => return Err(Error::Raw("invalid colour filter period".into())),
    };
    let residual = if sensor.rows == 0 || sensor.columns == 0 {
        &[]
    } else {
        // A nonempty residual is a validated subrange of the decoder's black table.
        // Consume it here, before returning exclusive access to the decoder.
        unsafe {
            std::slice::from_raw_parts(
                sensor.residual,
                sensor.rows as usize * sensor.columns as usize,
            )
        }
    };
    let calibration = sensor.calibration(residual, applied_balance)?;
    Ok((pattern, calibration))
}

impl Sensor {
    fn calibration(
        &self,
        residual: &[u32],
        applied_balance: Option<[f64; 3]>,
    ) -> Result<Calibration, Error> {
        // Fold the channel pedestals and any independent spatial residual into one
        // small repeating tile. This leaves even below-black measurements untouched.
        let period = self.period.max(1);
        let repeat = [self.columns, self.rows].map(|size| common_period(period, size.max(1)));
        let mut levels = Vec::new();
        for y in 0..repeat[1] {
            for x in 0..repeat[0] {
                let extra = if residual.is_empty() {
                    0
                } else {
                    residual[((y % self.rows) * self.columns + x % self.columns) as usize]
                };
                if self.period == 0 {
                    for channel in 0..3 {
                        levels.push(self.level(channel, extra)?);
                    }
                } else {
                    let channel = self.cfa[((y % period) * period + x % period) as usize];
                    levels.push(self.level(usize::from(channel), extra)?);
                }
            }
        }
        Ok(Calibration {
            storage_max: u16::MAX,
            linearization: Vec::new(),
            repeat,
            levels,
            column_black_delta: Vec::new(),
            row_black_delta: Vec::new(),
            applied_balance,
        })
    }

    fn level(&self, channel: usize, residual: u32) -> Result<Levels, Error> {
        let black = f64::from(self.black[channel]) + f64::from(residual);
        let white = f64::from(self.white[channel]);
        if black >= white {
            return Err(Error::Raw("black level reaches camera white".into()));
        }
        let limit = f64::from(self.linear_max[channel]);
        Ok(Levels {
            black,
            white,
            linear_limit: (limit > black).then_some(LinearLimit::Code(limit)),
        })
    }
}

fn common_period(a: u32, b: u32) -> u32 {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a / x * b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_budget_leaves_capacity_and_never_starves_a_worker() {
        for cpus in 0..=128 {
            let count = shared_threads(cpus, 1);
            assert!((1..=8).contains(&count));
            assert!(count as usize <= cpus.saturating_sub(2).max(1));
            for share in 0..=8 {
                assert!((1..=count).contains(&shared_threads(cpus, share)));
            }
        }
        assert_eq!(shared_threads(4, 1), 2);
        assert_eq!(shared_threads(18, 0), 8);
        assert_eq!(shared_threads(18, 2), 4);
        assert_eq!(shared_threads(18, usize::MAX), 1);
    }

    #[test]
    fn invalid_or_missing_gains_do_not_invent_a_sensor_neutral() {
        assert_eq!(gains([2., 1.25, 1.5]), Some([1.6, 1., 1.2]));
        for channel in 0..3 {
            for gain in [0., -1., f64::NAN, f64::INFINITY] {
                let mut rgb = [2., 1.25, 1.5];
                rgb[channel] = gain;
                assert_eq!(gains(rgb), None);
            }
        }
    }

    #[test]
    fn spatial_black_and_green_pedestals_repeat_independently() {
        let sensor = Sensor {
            black: [10, 20, 30, 40],
            white: [100; 4],
            linear_max: [0; 4],
            period: 2,
            cfa: std::array::from_fn(|i| [0, 1, 3, 2][i % 4]),
            rows: 1,
            columns: 3,
            residual: std::ptr::null(),
        };
        let calibration = sensor.calibration(&[1, 2, 3], None).unwrap();
        assert_eq!(calibration.repeat, [6, 2]);
        let black: Vec<_> = calibration.levels.iter().map(|l| l.black).collect();
        assert_eq!(
            black,
            [11., 22., 13., 21., 12., 23., 41., 32., 43., 31., 42., 33.]
        );
        assert!(sensor.calibration(&[1, 60, 3], None).is_err());
    }
}
