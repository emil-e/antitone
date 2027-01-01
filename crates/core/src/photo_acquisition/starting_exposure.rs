//! Digital starting exposure from the embedded preview and matching camera samples.
use crate::{
    Error,
    capture::PreviewResult,
    embedded_preview::Preview,
    evaluation::Context,
    exposure_reference::{self, ReferenceExposure, UnavailableReference as Unavailable},
    gpu::submission::Queue,
    processing::exposure_multiplier,
    scan::LoadedCapture,
};
use std::sync::{Arc, OnceLock};

#[cfg(feature = "gpu")]
impl super::Photos {
    /// A thumbnail hit may have no native lease. Only acquire one for a new
    /// measurement with an embedded reference.
    pub(super) async fn starting_exposure(
        &self,
        key: &crate::source_recipe::SourceKey,
        facts: Arc<super::PhotoFacts>,
        mut capture: Option<Arc<LoadedCapture>>,
        priority: crate::capture::Priority,
        context: &Context,
        queue: &Queue,
    ) -> Result<ReferenceExposure, Error> {
        if let Some(value) = facts.reference.get() {
            return Ok(value.clone());
        }
        let crate::source_recipe::Inputs::Capture(key) = key.inputs() else {
            return Err(Error::Project(
                "missing RGB source exposure baseline".into(),
            ));
        };
        let preview = self.captures.load_preview(key.clone()).await;
        if let Some(value) = facts.reference.get() {
            return Ok(value.clone());
        }
        if matches!(preview, Ok(Some(_))) {
            if capture.is_none() {
                capture = Some(self.captures.load_capture(key.clone(), priority).await?);
            }
            if capture.as_ref().is_some_and(|source| !key.matches(source)) {
                return Err(Error::Project(
                    "metering source differs from registered capture".into(),
                ));
            }
        }
        let context = context.clone();
        let queue = queue.clone();
        crate::background::run(move |stop| {
            // A thumbnail and a viewer may reach the same registration together.
            // A cancelled read must not publish an unavailable exposure for the next waiter.
            let _guard = facts.metering.lock().unwrap();
            meter(&facts.reference, preview, |preview| {
                let source = capture
                    .as_deref()
                    .expect("a comparable preview has a capture");
                measure(source, preview, &context, &queue, || stop.is_cancelled())
            })
        })
        .await
        .map_err(|_| Error::UnusableSample("source preparation panicked"))?
    }
}

fn meter(
    reference: &OnceLock<ReferenceExposure>,
    preview: PreviewResult,
    sample: impl FnOnce(&Preview) -> Result<ReferenceExposure, Error>,
) -> Result<ReferenceExposure, Error> {
    if let Some(value) = reference.get() {
        return Ok(value.clone());
    }
    let value = match preview {
        Ok(Some(preview)) => sample(&preview)?,
        Ok(None) => ReferenceExposure::Unavailable(Unavailable::NoUsablePreview),
        Err(reason) => {
            log::debug!(reason = reason.as_str(); "digital_preview_reference_unavailable");
            ReferenceExposure::Unavailable(Unavailable::ReadFailed)
        }
    };
    Ok(reference.get_or_init(|| value).clone())
}

#[cfg(all(test, feature = "render"))]
pub(crate) fn digital_reference(
    source: &LoadedCapture,
    context: &Context,
    queue: &Queue,
) -> ReferenceExposure {
    let preview = crate::embedded_preview::read(source.path(), source.info());
    meter(&OnceLock::new(), preview, |preview| {
        measure(source, preview, context, queue, || false)
    })
    .unwrap()
}

#[cfg(test)]
mod capture_retention_tests;
#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "ocio-reference"))]
mod photographic;

fn measure(
    source: &LoadedCapture,
    preview: &Preview,
    context: &Context,
    queue: &Queue,
    cancelled: impl Fn() -> bool,
) -> Result<ReferenceExposure, Error> {
    let recipe = crate::source_recipe::SourceRecipe::from_capture(source, None);
    let matrix = recipe.transforms().as_shot.ok_or(Error::UnusableSample(
        "Digital requires an as-shot camera white",
    ))?;
    measure_digital(
        context,
        queue,
        recipe.original(source, None)?,
        matrix,
        preview,
        cancelled,
    )
}

/// Meter as-shot AP1 against a comparable embedded preview, before any grade.
/// The camera value is shared with rendering; the meter owns only the reduced grid.
#[cfg(feature = "gpu")]
pub fn measure_digital(
    context: &crate::evaluation::Context,
    queue: &crate::gpu::submission::Queue,
    light: crate::evaluation::Value,
    as_shot_to_ap1: glam::DMat3,
    preview: &Preview,
    cancelled: impl Fn() -> bool,
) -> Result<ReferenceExposure, Error> {
    use crate::photographic::camera::measurement;

    crate::capture::validate_camera_matrix(as_shot_to_ap1)?;
    let area = crate::geometry::source_region(light.domain().finite()?)?;
    let size = measurement::size(area);
    estimate_grid(size, as_shot_to_ap1, preview, || {
        let grid = measurement::read(context, queue, light, area, cancelled)?;
        Ok(move |[x, y]: [u32; 2]| Ok(grid[(y * size[0] + x) as usize]))
    })
}

fn estimate_grid<F>(
    [width_cells, height_cells]: [u32; 2],
    matrix: glam::DMat3,
    preview: &Preview,
    prepare: impl FnOnce() -> Result<F, Error>,
) -> Result<ReferenceExposure, Error>
where
    F: Fn([u32; 2]) -> Result<glam::DVec3, Error>,
{
    let unavailable = |reason| Ok(ReferenceExposure::Unavailable(reason));
    let native = match preview.capture_flip {
        0 | 3 => [width_cells, height_cells],
        5 | 6 => [height_cells, width_cells],
        _ => return unavailable(Unavailable::UnsupportedOrientation),
    };
    let aspect = f64::from(native[0]) / f64::from(native[1]);
    let Some([left, top, width, height]) = reference_frame(&preview.rgb, aspect) else {
        return unavailable(Unavailable::IncomparableFraming);
    };
    let grid = [width.min(native[0]), height.min(native[1])]
        .map(|side| ((f64::from(side) * 0.8).floor() as u32).clamp(1, 64));
    if ((grid[0] * grid[1]) as usize) < exposure_reference::MIN_SAMPLES {
        return unavailable(Unavailable::InsufficientSamples);
    }
    let sample = prepare()?;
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
            let camera = sample([
                (sx * f64::from(width_cells)) as u32,
                (sy * f64::from(height_cells)) as u32,
            ])?;
            let raw_y = weights.dot(matrix * camera);
            let rgb = preview
                .rgb
                .get_pixel(
                    left + (u * f64::from(width)) as u32,
                    top + (v * f64::from(height)) as u32,
                )
                .0;
            let target_y = preview.luminance(rgb);
            Ok((raw_y, target_y))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    match exposure_reference::estimate(samples) {
        Some(value) if exposure_multiplier(value.ev).is_ok() => {
            Ok(ReferenceExposure::Matched(value))
        }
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
