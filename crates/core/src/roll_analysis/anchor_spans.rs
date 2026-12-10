//! Fit channel gamma balance from the measured film base and dense picture tails.
use super::*;
use crate::color::opponent_coordinates;

/// Fit balance from native-camera transmissions. Invalid spans are errors;
/// a valid pair can still abstain when its balance cannot be used.
pub fn balance_from_anchors(dmin: DVec3, dense: DVec3) -> Result<Option<Balance>, Error> {
    let spans = density_spans(dmin, dense)?;
    if spans.min_element() <= MIN_ANCHOR_LOG_SPAN {
        return Ok(None);
    }
    let coordinates = opponent_coordinates(spans.ln());
    Ok(Balance {
        warmth: coordinates.x,
        tint: coordinates.y,
    }
    .validate()
    .ok())
}

/// Fit channel gammas using measured dense tails without retaining those tails.
pub fn estimate_anchors(
    frames: &[FrameSamples<'_>],
    input: InputInterpretation,
    film_base: DVec3,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<NegativeInput>, Error> {
    if cancelled() {
        return Ok(None);
    }
    let InputInterpretation::Film(FilmInterpretation::Negative {
        response,
        gamma,
        gamma_balance: balance,
        ..
    }) = input
    else {
        return Err(Error::InvalidParameter(
            "roll analysis requires a negative input",
        ));
    };
    let Some(dense) = estimate_dmax(frames, cancelled)? else {
        return Ok(None);
    };
    let negative = NegativeInput {
        calibration: Calibration { dmin: film_base },
        response,
        gamma,
        gamma_balance: balance_from_anchors(film_base, dense)?.unwrap_or(balance),
    };
    negative.channel_gammas()?;
    Ok(Some(negative))
}

pub(crate) fn grade_anchors(
    frames: &[FrameSamples<'_>],
    negative: NegativeInput,
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<(Proposal, f64)>, Error> {
    if cancelled() {
        return Ok(None);
    }
    let matrices: Vec<_> = frames.iter().map(|f| f.camera_to_ap1).collect();
    for &matrix in &matrices {
        validate_camera_matrix(matrix)?;
    }
    let picture = SampleBatch::new(frames.iter().map(|frame| frame.picture));
    let Some((wb, balance_counts)) =
        median_wb::estimate(&picture, negative, &matrices, model, cancelled)?
    else {
        return Ok(None);
    };
    let Some((classifier_ev, exposure_counts)) =
        meter_exposure(&picture, negative, &matrices, wb, model, cancelled)?
    else {
        return Ok(None);
    };
    let classifier_gain = classifier_ev.exp2();
    if !classifier_gain.is_finite() || classifier_gain <= 0. {
        return Err(Error::NumericalOverflow);
    }

    let statistics = frames
        .iter()
        .zip(balance_counts.into_iter().zip(exposure_counts))
        .map(
            |(frame, (balance_samples, exposure_samples))| FrameStatistics {
                film_samples: frame.film.len(),
                picture_samples: frame.picture.len(),
                balance_eligible: frame.picture.len(),
                balance_samples,
                exposure_samples,
                grayness: None,
            },
        )
        .collect();
    Ok((!cancelled()).then(|| {
        let proposal = Proposal {
            negative,
            baseline: FilmBaseline { wb, exposure: 0. },
            photos: vec![AdjustmentLayerSettings::default(); frames.len()],
            frames: statistics,
        };
        (proposal, classifier_ev)
    }))
}

#[cfg(test)]
mod tests;
