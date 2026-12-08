//! Segment the display proxy to admit original-site white-balance evidence.
use crate::Error;
use burn::tensor::{Device, Tensor, TensorData};
use std::sync::LazyLock;

#[allow(dead_code, clippy::all)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/inference/segformer-b0.rs"));
}

const INPUT: usize = 512;
const OUTPUT: usize = 128;
const CLASSES: usize = 150;

#[derive(Clone, Copy)]
pub(crate) struct SemanticWb {
    device: &'static LazyLock<Device>,
}

impl SemanticWb {
    pub(crate) fn new(device: &'static LazyLock<Device>) -> Self {
        Self { device }
    }

    pub(crate) fn load(self) -> Classifier {
        let device = LazyLock::force(self.device);
        Classifier {
            device,
            model: generated::Model::from_embedded(device),
        }
    }

    /// Package verification exercises the same classifier without opening a window.
    pub(crate) fn check_runtime(self) -> Result<(), Error> {
        let mut classifier = self.load();
        let preview = image::RgbImage::from_pixel(16, 16, image::Rgb([128; 3]));
        classifier.keep(&preview, &[[0.5, 0.5]], &mut || false)?;
        Ok(())
    }
}

pub(crate) struct Classifier {
    device: &'static Device,
    model: generated::Model,
}

fn runtime_error(error: impl std::fmt::Display) -> Error {
    Error::Rendering(format!("Analyze semantic WB: {error}"))
}

impl Classifier {
    pub(crate) fn keep(
        &mut self,
        preview: &image::RgbImage,
        sites: &[[f64; 2]],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<Vec<bool>>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let pixels = image::imageops::resize(
            preview,
            INPUT as u32,
            INPUT as u32,
            image::imageops::FilterType::Triangle,
        );
        let mut data = vec![0.; 3 * INPUT * INPUT];
        let mean = [123.675, 116.28, 103.53];
        let sd = [58.395, 57.12, 57.375];
        for (i, pixel) in pixels.pixels().enumerate() {
            for c in 0..3 {
                data[c * INPUT * INPUT + i] = (f32::from(pixel[c]) - mean[c]) / sd[c];
            }
        }
        let pixels = Tensor::from_data(TensorData::new(data, [1, 3, INPUT, INPUT]), self.device);
        let output = self.model.forward(pixels);
        if output.dims() != [1, CLASSES, OUTPUT, OUTPUT] {
            return Err(runtime_error("Unexpected inference output shape"));
        }
        let logits = output
            .try_into_data()
            .map_err(runtime_error)?
            .try_into_vec::<f32>()
            .map_err(runtime_error)?;
        if logits.iter().any(|value| !value.is_finite()) {
            return Err(runtime_error("Nonfinite inference output"));
        }
        if cancelled() {
            return Ok(None);
        }
        sites
            .iter()
            .map(|&site| keep_site(&logits, site))
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }
}

fn keep_site(logits: &[f32], point: [f64; 2]) -> Result<bool, Error> {
    let (class, confidence, vegetation) = site_class(logits, point)?;
    Ok(keep_class(class, confidence, vegetation))
}

fn keep_class(class: usize, confidence: f32, vegetation: f32) -> bool {
    vegetation < 0.75 && (!matches!(class, 2 | 13) || confidence < 0.75)
}

fn site_class(logits: &[f32], point: [f64; 2]) -> Result<(usize, f32, f32), Error> {
    let [x, y] = point.map(|v| (v * OUTPUT as f64 - 0.5).clamp(0., (OUTPUT - 1) as f64));
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(OUTPUT - 1), (y0 + 1).min(OUTPUT - 1));
    let (fx, fy) = (x.fract() as f32, y.fract() as f32);
    let mut values = [0.; CLASSES];
    let (mut top, mut peak) = (0, f32::NEG_INFINITY);
    let (planes, _) = logits.as_chunks::<{ OUTPUT * OUTPUT }>();
    for (i, plane) in planes.iter().enumerate() {
        let a = (1. - fx) * plane[y0 * OUTPUT + x0] + fx * plane[y0 * OUTPUT + x1];
        let b = (1. - fx) * plane[y1 * OUTPUT + x0] + fx * plane[y1 * OUTPUT + x1];
        let v = (1. - fy) * a + fy * b;
        if !v.is_finite() {
            return Err(runtime_error("nonfinite logits"));
        }
        values[i] = v;
        if v > peak {
            top = i;
            peak = v;
        }
    }
    let weights = values.map(|v| (v - peak).exp());
    let total: f32 = weights.iter().sum();
    // ADE20K tree, grass, plant, flower and palm.
    let vegetation: f32 = [4, 9, 17, 66, 72].into_iter().map(|i| weights[i]).sum();
    Ok((top, total.recip(), vegetation / total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_vegetation_confidence_can_veto_a_site() {
        let mut scores = vec![0.; CLASSES * OUTPUT * OUTPUT];
        scores[4 * OUTPUT * OUTPUT] = 8.;
        scores[17 * OUTPUT * OUTPUT] = 8.;
        let (_, top, vegetation) = site_class(&scores, [0., 0.]).unwrap();
        assert!(top < 0.75 && vegetation >= 0.75);
        assert!(!keep_site(&scores, [0., 0.]).unwrap());
    }

    #[test]
    fn filters_only_a_confident_class_at_the_requested_site() {
        let mut scores = vec![0.; CLASSES * OUTPUT * OUTPUT];
        scores[13 * OUTPUT * OUTPUT] = 12.;
        assert!(!keep_site(&scores, [0., 0.]).unwrap());
        assert!(keep_site(&scores, [1., 1.]).unwrap());
        assert!(keep_site(&scores, [1. / OUTPUT as f64, 1. / OUTPUT as f64]).unwrap());
        scores[21 * OUTPUT * OUTPUT] = 16.;
        assert!(keep_site(&scores, [0., 0.]).unwrap());
    }
}
