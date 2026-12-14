//! Worker-side source preparation. Acquisition resolves Digital exposure once;
//! AP1 production uses the completed normalization without IO or re-metering accepted edits.
#[cfg(all(test, feature = "ocio-reference"))]
use crate::source::FileKey;
use crate::{
    Error,
    embedded_preview::Preview,
    exposure_reference::{self, ReferenceExposure, UnavailableReference as Unavailable},
    processing::{InputInterpretation, exposure_multiplier},
    scan::{CameraPixels, DevelopedSource},
    source::PreviewResult,
};
use std::sync::{Arc, OnceLock};

pub struct PreparedSource {
    pub source: Arc<DevelopedSource>,
    pub reference: Option<ReferenceExposure>,
    pub proxy: Option<Arc<CameraPixels>>,
}

/// Resolve missing Digital exposure from supplied camera data and preview.
pub fn prepare_developed(
    store: Option<&Arc<CameraPixels>>,
    reference: &OnceLock<ReferenceExposure>,
    input: impl Into<InputInterpretation>,
    source: &Arc<DevelopedSource>,
    preview: PreviewResult,
) -> Result<PreparedSource, Error> {
    let input = input.into();
    crate::photo_acquisition::require_compatible_white_balance(input, source.white_balance())?;
    if input.is_negative() {
        return Ok(PreparedSource {
            source: source.clone(),
            reference: None,
            proxy: None,
        });
    }
    let mut sampled = None;
    let value = reference.get_or_init(|| {
        resolve(preview, || {
            let proxy = store
                .cloned()
                .map_or_else(|| CameraPixels::from_source(source).map(Arc::new), Ok)?;
            sampled = Some(proxy.clone());
            Ok(proxy)
        })
    });
    Ok(PreparedSource {
        source: source.clone(),
        reference: Some(value.clone()),
        proxy: sampled,
    })
}

/// Resolve and memoize Digital starting exposure from an acquired camera proxy.
#[cfg(any(feature = "gpu", test))]
pub fn meter_proxy(
    reference: &OnceLock<ReferenceExposure>,
    input: InputInterpretation,
    proxy: &Arc<CameraPixels>,
    preview: PreviewResult,
) {
    if !input.is_negative() {
        reference.get_or_init(|| resolve(preview, || Ok(proxy.clone())));
    }
}

fn resolve(
    preview: PreviewResult,
    sample: impl FnOnce() -> Result<Arc<CameraPixels>, Error>,
) -> ReferenceExposure {
    let preview = match preview {
        Ok(Some(preview)) => preview,
        Ok(None) => return ReferenceExposure::Unavailable(Unavailable::NoUsablePreview),
        Err(reason) => {
            log::debug!(reason = reason.as_str(); "digital_preview_reference_unavailable");
            return ReferenceExposure::Unavailable(Unavailable::ReadFailed);
        }
    };
    match sample() {
        Ok(proxy) => estimate(&proxy, &preview),
        Err(reason) => {
            log::debug!(reason = reason.to_string().as_str(); "digital_reference_sampling_unavailable");
            ReferenceExposure::Unavailable(Unavailable::ReadFailed)
        }
    }
}

#[cfg(test)]
pub(crate) fn native(
    store: Option<&Arc<CameraPixels>>,
    reference: &OnceLock<ReferenceExposure>,
    input: impl Into<InputInterpretation>,
    source: &Arc<DevelopedSource>,
) -> Result<PreparedSource, Error> {
    let input = input.into();
    let preview = if !input.is_negative() && reference.get().is_none() {
        let development = crate::source::Development::from_developed(
            source,
            crate::photo_acquisition::development_request(input).mode,
        )?;
        crate::embedded_preview::read(source.path(), &development)
    } else {
        Ok(None)
    };
    prepare_developed(store, reference, input, source, preview)
}

#[cfg(test)]
mod source_retention_tests;
#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "ocio-reference"))]
mod photographic;

fn estimate(proxy: &CameraPixels, preview: &Preview) -> ReferenceExposure {
    let unavailable = |reason| ReferenceExposure::Unavailable(reason);
    let [proxy_width, proxy_height] = proxy.dimensions();
    let native = match preview.capture_flip {
        0 | 3 => [proxy_width, proxy_height],
        5 | 6 => [proxy_height, proxy_width],
        _ => return unavailable(Unavailable::UnsupportedOrientation),
    };
    let aspect = f64::from(native[0]) / f64::from(native[1]);
    let Some([left, top, width, height]) = reference_frame(&preview.rgb, aspect) else {
        return unavailable(Unavailable::IncomparableFraming);
    };
    let grid = [width.min(native[0]), height.min(native[1])]
        .map(|side| ((f64::from(side) * 0.8).floor() as u32).clamp(1, 64));
    let weights = crate::color::AP1_TO_XYZ.transpose().y_axis;
    let samples = (0..grid[1])
        .flat_map(|y| (0..grid[0]).map(move |x| (x, y)))
        .map(|(x, y)| {
            let u = 0.1 + 0.8 * (f64::from(x) + 0.5) / f64::from(grid[0]);
            let v = 0.1 + 0.8 * (f64::from(y) + 0.5) / f64::from(grid[1]);
            let (sx, sy) = match preview.capture_flip {
                0 => (u, v),
                3 => (1. - u, 1. - v),
                5 => (1. - v, u),
                6 => (v, 1. - u),
                _ => unreachable!(),
            };
            let pixel = proxy.pixels()[(sy * f64::from(proxy_height)) as usize
                * proxy_width as usize
                + (sx * f64::from(proxy_width)) as usize];
            let camera = glam::DVec3::new(
                f64::from(pixel[0]),
                f64::from(pixel[1]),
                f64::from(pixel[2]),
            ) / 65535.;
            let raw_y = weights.dot(proxy.camera_to_ap1() * camera);
            let rgb = preview
                .rgb
                .get_pixel(
                    left + (u * f64::from(width)) as u32,
                    top + (v * f64::from(height)) as u32,
                )
                .0;
            let target_y = preview.luminance(rgb);
            (raw_y, target_y)
        });
    match exposure_reference::estimate(samples) {
        Some(value) if exposure_multiplier(value.ev).is_ok() => ReferenceExposure::Matched(value),
        Some(_) => unavailable(Unavailable::UnsupportedExposure),
        None => unavailable(Unavailable::InsufficientSamples),
    }
}

// Establish a centered letterbox viewport from source aspect, checking only the
// proposed margins so photographic black content cannot enlarge the removed border.
fn reference_frame(image: &image::RgbImage, aspect: f64) -> Option<[u32; 4]> {
    let [width, height] = [image.width(), image.height()];
    let matches = |w: u32, h: u32| {
        w > 0 && h > 0 && (aspect / (f64::from(w) / f64::from(h))).ln().abs() <= 0.05
    };
    if matches(width, height) {
        return Some([0, 0, width, height]);
    }
    let black = |pixel: &image::Rgb<u8>| pixel.0.iter().all(|v| *v <= 2);
    let inner_height = (f64::from(width) / aspect).round() as u32;
    if inner_height < height {
        let top = (height - inner_height) / 2;
        let bottom = top + inner_height;
        if top > 0
            && height - inner_height <= height / 2
            && matches(width, inner_height)
            && (0..height)
                .filter(|y| *y < top || *y >= bottom)
                .all(|y| (0..width).all(|x| black(image.get_pixel(x, y))))
        {
            return Some([0, top, width, inner_height]);
        }
    }
    let inner_width = (f64::from(height) * aspect).round() as u32;
    if inner_width < width {
        let left = (width - inner_width) / 2;
        let right = left + inner_width;
        if left > 0
            && width - inner_width <= width / 2
            && matches(inner_width, height)
            && (0..width)
                .filter(|x| *x < left || *x >= right)
                .all(|x| (0..height).all(|y| black(image.get_pixel(x, y))))
        {
            return Some([left, 0, inner_width, height]);
        }
    }
    None
}
