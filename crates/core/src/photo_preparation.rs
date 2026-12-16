//! Worker-side source preparation. Acquisition resolves Digital exposure once;
//! AP1 production uses the completed normalization without IO or re-metering accepted edits.
#[cfg(all(
    test,
    any(all(feature = "gpu", feature = "render"), feature = "ocio-reference")
))]
use crate::scan::DevelopedSource;
#[cfg(all(test, feature = "ocio-reference"))]
use crate::source::FileKey;
use crate::{
    Error,
    embedded_preview::Preview,
    exposure_reference::{self, ReferenceExposure, UnavailableReference as Unavailable},
    processing::exposure_multiplier,
    scan::CameraPixels,
    source::PreviewResult,
};
use std::sync::{Arc, OnceLock};

#[cfg(feature = "gpu")]
impl crate::photo_acquisition::Photos {
    /// Use the same Digital baseline for native and proxy consumers. Only a
    /// usable preview needs camera samples; warm hits require no worker dispatch.
    pub async fn starting_exposure(
        &self,
        key: &crate::source::SourceKey,
        facts: Arc<crate::photo_acquisition::PhotoFacts>,
        mut proxy: Option<Arc<CameraPixels>>,
        priority: crate::source::Priority,
    ) -> Result<(ReferenceExposure, Option<Arc<CameraPixels>>), Error> {
        if let Some(value) = facts.reference.get() {
            return Ok((value.clone(), proxy));
        }
        let preview = self.sources.load_preview(key.clone()).await;
        if let Some(value) = facts.reference.get() {
            return Ok((value.clone(), proxy));
        }
        if proxy.is_none() && matches!(preview, Ok(Some(_))) {
            proxy = Some(self.sources.load_proxy(key.clone(), priority).await?);
        }
        crate::background::run(move |_| {
            let value = meter(&facts.reference, preview, || {
                Ok(proxy.clone().expect("usable preview has camera samples"))
            });
            (value, proxy)
        })
        .await
        .map_err(|_| Error::UnusableSample("source preparation panicked"))
    }
}

fn meter(
    reference: &OnceLock<ReferenceExposure>,
    preview: PreviewResult,
    sample: impl FnOnce() -> Result<Arc<CameraPixels>, Error>,
) -> ReferenceExposure {
    reference.get_or_init(|| resolve(preview, sample)).clone()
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

#[cfg(all(
    test,
    any(all(feature = "gpu", feature = "render"), feature = "ocio-reference")
))]
pub(crate) fn digital_reference(source: &DevelopedSource) -> ReferenceExposure {
    let development = crate::source::Development::from_developed(
        source,
        crate::source::DevelopmentWhiteBalance::AsShot,
    )
    .unwrap();
    let preview = crate::embedded_preview::read(source.path(), &development);
    resolve(preview, || {
        CameraPixels::from_source(source)
            .map(Arc::new)
            .map_err(Into::into)
    })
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
