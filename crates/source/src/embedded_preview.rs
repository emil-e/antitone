//! Bounded, colour-managed camera-preview data shared by display and source preparation.
use image::{ImageDecoder, metadata::Orientation};
use std::borrow::Cow;

pub(crate) const MAX_EDGE: u32 = 256;

#[cfg(test)]
mod tests;

pub struct Preview {
    pub rgb: image::RgbImage,
    pub capture_flip: i32,
    color_space: ColorSpace,
}

#[derive(Clone, Copy)]
enum ColorSpace {
    Srgb,
    AdobeRgb,
}

impl ColorSpace {
    fn from_exif(value: i32) -> Option<Self> {
        match value {
            1 => Some(Self::Srgb),
            2 => Some(Self::AdobeRgb),
            _ => None,
        }
    }

    fn luminance(self, rgb: [u8; 3]) -> f64 {
        let linear = rgb.map(|code| {
            let value = f64::from(code) / 255.;
            match self {
                Self::Srgb if value <= 0.04045 => value / 12.92,
                Self::Srgb => ((value + 0.055) / 1.055).powf(2.4),
                Self::AdobeRgb => value.powf(563. / 256.),
            }
        });
        let weights = match self {
            Self::Srgb => [0.2126, 0.7152, 0.0722],
            // D65 luminance row: https://drafts.csswg.org/css-color-4/conversions.js.
            Self::AdobeRgb => [591459. / 1989134., 6239551. / 9945670., 374412. / 4972835.],
        };
        weights[0] * linear[0] + weights[1] * linear[1] + weights[2] * linear[2]
    }
}

impl Preview {
    /// Already oriented sRGB pixels with the original capture pose.
    pub fn from_srgb(rgb: image::RgbImage, capture_flip: i32) -> Self {
        Self {
            rgb,
            capture_flip,
            color_space: ColorSpace::Srgb,
        }
    }

    pub fn luminance(&self, rgb: [u8; 3]) -> f64 {
        self.color_space.luminance(rgb)
    }

    /// Display conversion is separate from metering, which preserves native-gamut luminance.
    pub fn srgb(&self) -> Result<Cow<'_, image::RgbImage>, String> {
        match self.color_space {
            ColorSpace::Srgb => Ok(Cow::Borrowed(&self.rgb)),
            ColorSpace::AdobeRgb => {
                let xy = |x, y| lcms2::CIExyY { x, y, Y: 1. };
                let primaries = lcms2::CIExyYTRIPLE {
                    Red: xy(0.64, 0.33),
                    Green: xy(0.21, 0.71),
                    Blue: xy(0.15, 0.06),
                };
                let curve = lcms2::ToneCurve::new(563. / 256.);
                let profile = lcms2::Profile::new_rgb(
                    &xy(0.3127, 0.3290),
                    &primaries,
                    &[&curve, &curve, &curve],
                )
                .map_err(|e| e.to_string())?;
                let mut rgb = self.rgb.clone();
                to_srgb(&mut rgb, &profile)?;
                Ok(Cow::Owned(rgb))
            }
        }
    }

    /// Put the display texture on source axes so project orientation replaces the capture pose.
    pub fn source_srgb(&self) -> Result<Cow<'_, image::RgbImage>, String> {
        let rgb = self.srgb()?;
        let capture = libraw_orientation(self.capture_flip)
            .ok_or("unsupported capture orientation for embedded preview")?;
        let inverse = match capture {
            Orientation::NoTransforms => return Ok(rgb),
            Orientation::Rotate90 => Orientation::Rotate270,
            Orientation::Rotate270 => Orientation::Rotate90,
            reflection_or_half_turn => reflection_or_half_turn,
        };
        let mut image = image::DynamicImage::ImageRgb8(rgb.into_owned());
        image.apply_orientation(inverse);
        Ok(Cow::Owned(image.into_rgb8()))
    }

    pub fn retained_bytes(&self) -> u64 {
        (std::mem::size_of::<Self>() + self.rgb.as_raw().capacity()) as u64
    }
}

pub fn read(
    path: &std::path::Path,
    expected: &crate::Development,
) -> Result<Option<std::sync::Arc<Preview>>, String> {
    let wb = Some(expected.white_balance);
    let (mut raw, actual) = crate::Development::read_header(
        path,
        crate::DevelopmentRequest::new(expected.mode).with_white_balance(wb),
    )
    .map_err(|e| e.to_string())?;
    if &actual != expected {
        return Err("embedded preview source differs from the requested development".into());
    }
    let Some(thumbnail) = raw.embedded_thumbnail().map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let mut preview = decode(thumbnail)?;
    if let Some(preview) = &mut preview {
        preview.capture_flip = raw
            .metadata()
            .capture_flip()
            .map_err(|error| error.to_string())?;
    }
    Ok(preview.map(std::sync::Arc::new))
}

fn check_rgb_length([width, height]: [u32; 2], bytes: usize, depth: u64) -> Result<(), String> {
    let pixels = u64::from(width) * u64::from(height);
    if !matches!(width, 1..=8192)
        || !matches!(height, 1..=8192)
        || pixels * 3 * depth > 96 * 1024 * 1024
    {
        return Err("embedded RGB preview dimensions exceed limits".into());
    }
    if pixels * 3 * depth != bytes as u64 {
        return Err("embedded RGB preview length mismatch".into());
    }
    Ok(())
}

pub fn decode(thumbnail: crate::raw::EmbeddedThumbnail) -> Result<Option<Preview>, String> {
    use crate::raw::ThumbnailFormat;
    let declared = ColorSpace::from_exif(thumbnail.color_space);
    let (mut image, profile, orientation) = match thumbnail.format {
        ThumbnailFormat::Rgb8([width, height]) => {
            check_rgb_length([width, height], thumbnail.data.len(), 1)?;
            let rgb = image::RgbImage::from_raw(width, height, thumbnail.data)
                .ok_or("embedded RGB8 preview length mismatch")?;
            (image::DynamicImage::ImageRgb8(rgb), thumbnail.icc, None)
        }
        ThumbnailFormat::Rgb16 {
            dimensions: [width, height],
            big_endian,
        } => {
            check_rgb_length([width, height], thumbnail.data.len(), 2)?;
            let read = if big_endian {
                u16::from_be_bytes
            } else {
                u16::from_le_bytes
            };
            let samples = thumbnail
                .data
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(read)
                .collect::<Vec<_>>();
            let rgb = image::ImageBuffer::from_raw(width, height, samples)
                .ok_or("embedded RGB16 preview length mismatch")?;
            (image::DynamicImage::ImageRgb16(rgb), thumbnail.icc, None)
        }
        ThumbnailFormat::Jpeg => {
            let mut decoder =
                image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(thumbnail.data))
                    .map_err(|e| e.to_string())?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(96 * 1024 * 1024);
            decoder.set_limits(limits).map_err(|e| e.to_string())?;
            let profile = decoder
                .icc_profile()
                .map_err(|e| e.to_string())?
                .or(thumbnail.icc);
            if profile.is_none() && declared.is_none() {
                return Ok(None);
            }
            let orientation = decoder
                .exif_metadata()
                .map_err(|e| e.to_string())?
                .as_deref()
                .and_then(Orientation::from_exif_chunk);
            (
                image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?,
                profile,
                orientation,
            )
        }
    };
    if profile.is_none() && declared.is_none() {
        return Ok(None);
    }
    let Some(orientation) = orientation.or_else(|| libraw_orientation(thumbnail.flip)) else {
        return Ok(None);
    };
    image.apply_orientation(orientation);
    let edge = MAX_EDGE;
    if image.width() > edge || image.height() > edge {
        image = image.thumbnail(edge, edge);
    }
    let (rgb, color_space) = if let Some(profile) = profile {
        let input = lcms2::Profile::new_icc(&profile).map_err(|e| e.to_string())?;
        let rgb = if let image::DynamicImage::ImageRgb16(rgb) = image {
            rgb16_to_srgb(&rgb, &input)?
        } else {
            let mut rgb = image.into_rgb8();
            to_srgb(&mut rgb, &input)?;
            rgb
        };
        (rgb, ColorSpace::Srgb)
    } else {
        (
            image.into_rgb8(),
            declared.expect("unlabelled previews without ICC were excluded"),
        )
    };
    Ok(Some(Preview {
        rgb,
        capture_flip: thumbnail.flip,
        color_space,
    }))
}

fn libraw_orientation(flip: i32) -> Option<Orientation> {
    let exif = *[1, 2, 4, 3, 5, 8, 6, 7].get(flip as usize)?;
    Orientation::from_exif(exif)
}

// Keep scanner samples at their stored precision through profile conversion.
fn rgb16_to_srgb(
    rgb: &image::ImageBuffer<image::Rgb<u16>, Vec<u16>>,
    input: &lcms2::Profile,
) -> Result<image::RgbImage, String> {
    let output = lcms2::Profile::new_srgb();
    let transform = lcms2::Transform::<[u16; 3], [u8; 3]>::new(
        input,
        lcms2::PixelFormat::RGB_16,
        &output,
        lcms2::PixelFormat::RGB_8,
        lcms2::Intent::RelativeColorimetric,
    )
    .map_err(|e| e.to_string())?;
    let mut out = image::RgbImage::new(rgb.width(), rgb.height());
    transform.transform_pixels(
        rgb.as_raw().as_chunks::<3>().0,
        out.as_mut().as_chunks_mut::<3>().0,
    );
    Ok(out)
}

fn to_srgb(rgb: &mut image::RgbImage, input: &lcms2::Profile) -> Result<(), String> {
    let output = lcms2::Profile::new_srgb();
    let transform = lcms2::Transform::<u8, u8>::new(
        input,
        lcms2::PixelFormat::RGB_8,
        &output,
        lcms2::PixelFormat::RGB_8,
        lcms2::Intent::RelativeColorimetric,
    )
    .map_err(|e| e.to_string())?;
    transform.transform_in_place(rgb.as_mut());
    Ok(())
}
