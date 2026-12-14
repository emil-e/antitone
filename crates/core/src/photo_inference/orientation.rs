//! Apply the frozen linear head to a row-major 3×3 pool of normalized patch tokens.

use super::{read_output, runtime_error};
use crate::{Error, geometry::QuarterTurns};
use antitone_dinov2::{FEATURES, PHOTO_PATCH_SIDE, PHOTO_TOKENS};
use burn::tensor::Tensor;

const GRID: usize = 3;
const CELL: usize = PHOTO_PATCH_SIDE / GRID;
const INPUTS: usize = GRID * GRID * FEATURES;
const CLASSES: usize = 4;
const ROW_BYTES: usize = CLASSES * size_of::<f64>();

static HEAD: &[u8; (INPUTS + 1) * ROW_BYTES] =
    include_bytes!("../../model/photo/clockwise-turn.f64");

pub(super) fn turn(tokens: Tensor<3>) -> Result<QuarterTurns, Error> {
    let patch_tokens = tokens.slice([0..1, 1..PHOTO_TOKENS, 0..FEATURES]);
    let pooled = patch_tokens
        .reshape([GRID, CELL, GRID, CELL, FEATURES])
        .mean_dim(3)
        .mean_dim(1)
        .reshape([INPUTS]);
    let features = read_output(pooled, [INPUTS])?;

    classify(logits(&features)).ok_or_else(|| runtime_error("invalid orientation scores"))
}

fn logits(features: &[f32]) -> [f64; CLASSES] {
    let (rows, _) = HEAD.as_chunks::<ROW_BYTES>();
    let (bias, weights) = rows.split_last().expect("orientation bias");
    let decode = |row: &[u8; ROW_BYTES]| {
        let (values, _) = row.as_chunks::<8>();
        std::array::from_fn::<_, CLASSES, _>(|i| f64::from_le_bytes(values[i]))
    };
    let mut scores = decode(bias);
    for (&x, row) in features.iter().zip(weights) {
        for (sum, weight) in scores.iter_mut().zip(decode(row)) {
            *sum += f64::from(x) * weight;
        }
    }

    scores
}

fn classify(scores: [f64; CLASSES]) -> Option<QuarterTurns> {
    if !scores.iter().all(|value| value.is_finite()) {
        return None;
    }
    let mut best = 0;
    for k in 1..CLASSES {
        if scores[k] > scores[best] {
            best = k;
        }
    }

    Some(
        [
            QuarterTurns::Zero,
            QuarterTurns::One,
            QuarterTurns::Two,
            QuarterTurns::Three,
        ][best],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_near_ties_use_the_highest_score_without_a_confidence_cutoff() {
        assert_eq!(
            classify([-1., -1. + 1e-14, -2., -2.]),
            Some(QuarterTurns::One)
        );
        assert_eq!(classify([0., 0., 1., 1.]), Some(QuarterTurns::Two));
        assert_eq!(classify([0., f64::NAN, 1., 1.]), None);
    }
}
