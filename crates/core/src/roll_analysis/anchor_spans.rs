//! Fit channel gamma from the measured anchors and estimate a shared Film baseline.
use super::*;
use crate::{color::opponent_coordinates, processing::log_ratio};

const MIN_ANCHOR_LOG_SPAN: f64 = 1e-6;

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

fn density_spans(dmin: DVec3, dense: DVec3) -> Result<DVec3, Error> {
    let mut spans = DVec3::ZERO;
    for c in 0..3 {
        let reason = if !dmin[c].is_finite() || !dense[c].is_finite() {
            "references must be finite"
        } else if dense[c] <= 0. || dmin[c] <= dense[c] {
            "require Dmin RGB > Dmax RGB > 0"
        } else {
            let span = log_ratio(dmin[c], dense[c]);
            if span >= MIN_ANCHOR_LOG_SPAN {
                spans[c] = span;
                continue;
            }
            "references are too close together"
        };
        return Err(Error::InvalidCalibration { channel: c, reason });
    }
    Ok(spans)
}

fn estimate_dmax(
    frames: &[FrameSamples<'_>],
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<DVec3>, Error> {
    for frame in frames {
        if cancelled() {
            return Ok(None);
        }
        if frame.picture.len() > MAX_SAMPLES_PER_FRAME {
            return Err(Error::InvalidParameter(
                "roll analysis sample budget exceeded",
            ));
        }
        for p in frame.picture {
            for (channel, value) in p.to_array().into_iter().enumerate() {
                if !value.is_finite() {
                    return Err(Error::NonFinitePixel { channel });
                }
            }
        }
    }
    if cancelled() {
        return Ok(None);
    }

    // Equal frame influence, using original samples rather than averaged negatives.
    let contributors = frames.iter().filter(|f| !f.picture.is_empty());
    let endpoint_count =
        contributors
            .clone()
            .map(|f| f.picture.len())
            .min()
            .ok_or(Error::UnusableSample(
                "no eligible roll picture samples for Dmax",
            ))?;
    let picture: Vec<_> = contributors
        .flat_map(|f| (0..endpoint_count).map(move |i| centre_sample(f.picture, endpoint_count, i)))
        .collect();
    let dmax = DVec3::from_array(std::array::from_fn(|c| {
        let mut values: Vec<_> = picture.iter().map(|p| p[c]).collect();
        quantile(&mut values, 0.005)
    }));
    Ok((!cancelled()).then_some(dmax))
}

/// Prepare a baseline with the inferred roll WB, or the statistical fallback.
pub(crate) fn prepare_baseline(
    frames: &[FrameSamples<'_>],
    negative: NegativeInput,
    wb: Option<Balance>,
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<Proposal>, Error> {
    let (wb, counts) = match wb {
        Some(wb) => (wb, vec![0; frames.len()]),
        None => {
            let matrices: Vec<_> = frames.iter().map(|f| f.camera_to_ap1).collect();
            let picture = SampleBatch::new(frames.iter().map(|frame| frame.picture));
            let Some(fallback) =
                median_wb::estimate(&picture, negative, &matrices, model, cancelled)?
            else {
                return Ok(None);
            };
            fallback
        }
    };
    Ok((!cancelled()).then(|| Proposal {
        negative,
        baseline: FilmBaseline { wb, exposure: 0. },
        photos: vec![AdjustmentLayerSettings::default(); frames.len()],
        frames: counts
            .into_iter()
            .map(|balance_samples| FrameStatistics {
                balance_samples,
                exposure_samples: 0,
            })
            .collect(),
    }))
}

/// Complete the shared baseline after the final WB has been selected.
pub(crate) fn meter_baseline(
    proposal: &mut Proposal,
    frames: &[FrameSamples<'_>],
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<bool, Error> {
    if proposal.frames.len() != frames.len() {
        return Err(Error::UnusableSample("analysis statistics count changed"));
    }
    let matrices: Vec<_> = frames.iter().map(|frame| frame.camera_to_ap1).collect();
    let picture = SampleBatch::new(frames.iter().map(|frame| frame.picture));
    let Some((exposure, counts)) = meter_exposure(
        &picture,
        proposal.negative,
        &matrices,
        proposal.baseline.wb,
        model,
        cancelled,
    )?
    else {
        return Ok(false);
    };
    if !exposure.is_finite() {
        return Err(Error::NumericalOverflow);
    }
    if cancelled() {
        return Ok(false);
    }

    let limit = crate::processing::MAX_EXPOSURE;
    proposal.baseline.exposure = exposure.clamp(-limit, limit);
    for (stats, count) in proposal.frames.iter_mut().zip(counts) {
        stats.exposure_samples = count;
    }
    Ok(true)
}

fn meter_exposure(
    picture: &SampleBatch,
    negative: NegativeInput,
    matrices: &[DMat3],
    wb: Balance,
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<(f64, Vec<usize>)>, Error> {
    let wb = wb_matrix(wb)?;
    let mut luminances = vec![Vec::new(); picture.groups.len()];
    if !picture.read(model, negative, cancelled, |frame, _, positive| {
        // Working interpretation maps a negative native channel to black before AP1.
        if positive.min_element() < 0. {
            return Ok(());
        }
        let y = (AP1_TO_XYZ * (wb * matrices[frame] * positive)).y;
        if !y.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        if y > 0. {
            luminances[frame].push(y);
        }
        Ok(())
    })? {
        return Ok(None);
    }

    let mut medians = Vec::with_capacity(luminances.len());
    let mut counts = Vec::with_capacity(luminances.len());
    for values in &mut luminances {
        if cancelled() {
            return Ok(None);
        }
        counts.push(values.len());
        if !values.is_empty() {
            medians.push(quantile(values, 0.5));
        }
    }
    if medians.is_empty() {
        return Err(Error::UnusableSample(
            "no positive picture samples for roll exposure",
        ));
    }
    let key = quantile(&mut medians, 0.5);
    let ev = 0.18_f64.log2() - key.log2();
    Ok(Some((ev, counts)))
}

#[cfg(test)]
mod tests;
