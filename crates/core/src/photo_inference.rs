//! Read independent white-balance and orientation proposals from one photo encoding.

use crate::{Error, geometry::QuarterTurns};
use antitone_dinov2::Encoder;
use burn::tensor::{Tensor, TensorData};
use glam::{DVec2, Vec3};
use std::sync::OnceLock;

mod orientation;
mod preparation;
use preparation::{PATCHES, Photo, SITES};

#[allow(dead_code, clippy::all)]
mod expected_colour {
    include!(concat!(env!("OUT_DIR"), "/inference/expected-colour.rs"));
}

pub struct PhotoAnalysis {
    /// Per-frame vote in Bradford warmth/tint coordinates, before roll-level limits.
    pub wb: Option<DVec2>,
    /// Residual clockwise quarter-turn in the input's presented pose.
    pub turn: Option<QuarterTurns>,
}

/// Runs both photo heads against a shared, lazily loaded encoder.
pub struct Predictor {
    encoder: &'static Encoder,
    wb: OnceLock<expected_colour::Model>,
}

impl Predictor {
    pub const fn new(encoder: &'static Encoder) -> Self {
        Self {
            encoder,
            wb: OnceLock::new(),
        }
    }

    /// Propose white balance and orientation from a scene-linear AP1 positive and its support.
    /// Both slices are row-major; no supported chroma evidence yields no proposal.
    pub fn analyze(
        &self,
        [width, height]: [usize; 2],
        positive: &[Vec3],
        support: &[bool],
    ) -> Result<Option<PhotoAnalysis>, Error> {
        if width.checked_mul(height) != Some(positive.len()) || positive.len() != support.len() {
            return Err(runtime_error(
                "positive and support do not match photo size",
            ));
        }
        let Some(Photo {
            pixels,
            grid,
            mask,
            measured,
        }) = Photo::new([width, height], positive, support)
        else {
            return Ok(None);
        };
        let tokens = self.encoder.photo(pixels);
        let wb = self.balance(tokens.clone(), grid, mask, &measured);
        let turn = orientation::turn(tokens);

        // A readout can fail independently of the encoding and the other readout.
        let analysis = match (wb, turn) {
            (Ok(wb), Ok(turn)) => PhotoAnalysis {
                wb,
                turn: Some(turn),
            },
            (Ok(Some(wb)), Err(error)) => {
                log::warn!("Photo orientation unavailable: {error}");
                PhotoAnalysis {
                    wb: Some(wb),
                    turn: None,
                }
            }
            (Err(error), Ok(turn)) => {
                log::warn!("Photo white balance unavailable: {error}");
                PhotoAnalysis {
                    wb: None,
                    turn: Some(turn),
                }
            }
            (Err(error), Err(_)) | (Ok(None), Err(error)) => return Err(error),
        };
        Ok(Some(analysis))
    }

    fn balance(
        &self,
        tokens: Tensor<3>,
        grid: Vec<f32>,
        mask: Vec<f32>,
        measured: &[Option<DVec2>],
    ) -> Result<Option<DVec2>, Error> {
        let device = self.encoder.device();
        let model = self
            .wb
            .get_or_init(|| expected_colour::Model::from_embedded(device));
        let grid = Tensor::from_data(TensorData::new(grid, [1, SITES, SITES, 2]), device);
        let mask = Tensor::from_data(TensorData::new(mask, [1, SITES * SITES, 1]), device);
        let output = model.forward(tokens, grid, mask);
        let chroma = read_output(output, [1, PATCHES * PATCHES, 2])?;
        let expected = chroma
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| DVec2::new(f64::from(x), f64::from(y)));

        Ok(residual(expected, measured))
    }

    /// Check both heads of the packaged photo model without opening a window.
    pub fn check_runtime(&self) -> Result<(), Error> {
        let (size, pixels, support) = fixture();
        let actual = self
            .analyze(size, &pixels, &support)?
            .ok_or_else(|| runtime_error("synthetic fixture abstained"))?;
        // Independent Centred RGB WB reference and tuned orientation head on the trial encoder.
        let expected_wb = DVec2::new(0.025619778071897997, 0.3095374740151485);
        if actual.turn != Some(QuarterTurns::Three)
            || !actual
                .wb
                .is_some_and(|wb| (wb - expected_wb).abs().max_element() < 0.001)
        {
            return Err(runtime_error(format_args!(
                "synthetic fixture: expected {expected_wb} and three clockwise turns, got {:?} and {:?}",
                actual.wb, actual.turn
            )));
        }
        Ok(())
    }
}

fn runtime_error(error: impl std::fmt::Display) -> Error {
    Error::Rendering(format!("Photo model: {error}"))
}

fn read_output<const D: usize>(tensor: Tensor<D>, shape: [usize; D]) -> Result<Vec<f32>, Error> {
    if tensor.dims() != shape {
        return Err(runtime_error("unexpected inference output shape"));
    }
    let values = tensor
        .try_into_data()
        .map_err(runtime_error)?
        .try_into_vec::<f32>()
        .map_err(runtime_error)?;
    if values.iter().any(|value| !value.is_finite()) {
        return Err(runtime_error("nonfinite inference output"));
    }
    Ok(values)
}

fn residual(expected: impl Iterator<Item = DVec2>, measured: &[Option<DVec2>]) -> Option<DVec2> {
    let (sum, n) = expected
        .zip(measured)
        .filter_map(|(e, m)| m.map(|m| e - m))
        .fold((DVec2::ZERO, 0), |(sum, n), delta| (sum + delta, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

fn fixture() -> ([usize; 2], Vec<Vec3>, Vec<bool>) {
    let [width, height] = [101, 75];
    let mut pixels = Vec::new();
    let mut support = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let rgb = [
                55 + (x * 7 + y * 2 + 31) % 210,
                65 + (x * 2 + y * 5 + 43) % 245,
                50 + (x * 3 + y * 7 + 17) % 230,
            ];
            pixels.push(Vec3::from_array(rgb.map(|v| v as f32 / 1000.)));
            support.push(
                (6..height - 4).contains(&y) && (3..width - 8).contains(&x) && (x > 23 || y > 29),
            );
        }
    }
    ([width, height], pixels, support)
}

#[cfg(test)]
mod tests;
