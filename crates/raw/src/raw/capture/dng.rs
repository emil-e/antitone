use super::*;
use crate::{
    EmbeddedThumbnail, ThumbnailFormat,
    raw::{ffi_string, libraw_flip_from_tiff},
};
use antitone_dng_sdk as sdk;

mod acquisition;

pub(super) fn thumbnail(
    path: &Path,
    capture_flip: i32,
    preferred_edge: u32,
) -> Result<Option<EmbeddedThumbnail>, Error> {
    let Some(preview) =
        sdk::Preview::read(path, preferred_edge).map_err(|e| Error::Raw(e.to_string()))?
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

pub(super) fn inspect(path: &Path) -> Result<Header, Error> {
    let sensor = sdk::inspect(path, u32::MAX, &sdk::Cancellation::default())
        .map_err(|e| Error::Raw(e.to_string()))?;
    let (header, _) = split(sensor);
    Ok(header)
}

pub(super) fn decode(path: &Path) -> Result<Capture, Error> {
    let sdk::Decoded {
        header: sensor,
        samples,
    } = sdk::decode(path, u32::MAX, &sdk::Cancellation::default())
        .map_err(|e| Error::Raw(e.to_string()))?;
    let samples = match samples {
        sdk::Samples::CameraRgb(rgb) => Samples::CameraRgb(rgb),
        sdk::Samples::Mosaic(sites) => {
            let pattern = bayer(sensor.capture.cfa, sensor.active_origin)?;
            Samples::Mosaic { sites, pattern }
        }
    };
    // Stage 1 uses the IFD's byte or short container, not the range of its used bits.
    let storage_max = if sensor.capture.bits_per_sample == 8 {
        u16::from(u8::MAX)
    } else {
        u16::MAX
    };
    let (header, levels) = split(sensor);
    let linear_limit = (levels.linear_response_limit < 1.)
        .then_some(LinearLimit::Fraction(levels.linear_response_limit));
    let calibration = Calibration {
        storage_max,
        linearization: levels.table,
        repeat: levels.repeat,
        levels: levels
            .black
            .iter()
            .zip(levels.white.iter().cycle())
            .map(|(&black, &white)| Levels {
                black,
                white,
                linear_limit,
            })
            .collect(),
        column_black_delta: levels.delta_h,
        row_black_delta: levels.delta_v,
        applied_balance: None,
    };
    Ok(Capture {
        header,
        samples,
        calibration,
    })
}

fn bayer(mut cfa: [u8; 4], [x, y]: [u32; 2]) -> Result<ColourFilterArray, Error> {
    // DNG anchors both greens at the active origin. Name them before translating
    // to the stored raster so changing a margin cannot swap their populations.
    if let Some(green) = cfa[2..].iter_mut().find(|c| **c == 1) {
        *green = 3;
    }
    let phase = ((y & 1) * 2 + (x & 1)) as usize;
    let cells: [u8; 4] = std::array::from_fn(|i| cfa[i ^ phase]);
    ColourFilterArray::new(2, &cells)
}

fn split(sensor: sdk::SensorHeader) -> (Header, sdk::Levels) {
    let make = ffi_string(&sensor.capture.make);
    let model = ffi_string(&sensor.capture.model);
    let acquisition = acquisition::evidence(&sensor, &make, &model);
    let [x, y] = sensor.active_origin;
    let [width, height] = sensor.dimensions;
    let [recorded, linear, reconstructed] = sensor.opcodes.map(|list| {
        list.into_iter()
            .map(|op| match op {
                sdk::Opcode::BadPixel { marker, phase } => {
                    Correction::BadPixelMarker { marker, phase }
                }
                sdk::Opcode::BadPixels {
                    phase,
                    points,
                    rectangles,
                } => Correction::BadPixels {
                    phase,
                    points,
                    rectangles,
                },
                sdk::Opcode::GainMap(map) => Correction::GainMap(map),
                sdk::Opcode::Warp(warp) => Correction::Rectilinear(warp),
            })
            .collect()
    });
    let header = Header {
        make,
        model,
        date_time_original: *sensor.capture.capture_time.first_chunk().unwrap(),
        geometry: Geometry {
            raster: sensor.original_dimensions,
            active: Rect {
                x,
                y,
                width,
                height,
            },
            crop: sensor.default_crop.into(),
            exif_orientation: sensor.orientation,
        },
        acquisition,
        colour: Colour::Profile(Box::new(sensor.profile)),
        corrections: Corrections {
            recorded,
            linear,
            reconstructed,
        },
    };
    (header, sensor.levels)
}
