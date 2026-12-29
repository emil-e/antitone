//! Fit Gamma Balance from corrected densities and meter the working positives.
use super::*;
use crate::color::opponent_coordinates;

/// Invalid channel spans are errors. A measurable span can still require
/// a balance outside the supported controls, in which case the fit abstains.
pub fn balance_from_spans(spans: DVec3) -> Result<Option<Balance>, Error> {
    for (channel, span) in spans.to_array().into_iter().enumerate() {
        if !span.is_finite() || span < 1e-6 {
            return Err(Error::InvalidCalibration {
                channel,
                reason: "require a finite, positive corrected density span",
            });
        }
    }
    let coordinates = opponent_coordinates(spans.ln());
    Ok(Balance {
        warmth: coordinates.x,
        tint: coordinates.y,
    }
    .validate()
    .ok())
}

pub(super) fn fit_gamma(
    densities: &[Vec<DVec3>],
    negative: NegativeInput,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<FittedInversion>, Error> {
    let Some(spans) = dense_tails(densities, cancelled)? else {
        return Ok(None);
    };
    let Some(balance) = balance_from_spans(spans)? else {
        return Ok(Some(FittedInversion::unconstrained(negative)));
    };
    let mut fit = FittedInversion::unconstrained(negative);
    fit.negative.set_gamma_balance(balance);
    let mut plane = density_plane::RollCovariance::new();
    for picture in densities {
        if cancelled() {
            return Ok(None);
        }
        plane.add(picture);
    }
    Ok(Some(plane.constrain(fit)))
}

fn dense_tails(
    densities: &[Vec<DVec3>],
    cancelled: &impl Fn() -> bool,
) -> Result<Option<DVec3>, Error> {
    // Correct each site before choosing marginal tails: the source transform
    // can mix channels, so a triplet of independent scan quantiles has no meaning.
    let contributors = densities.iter().filter(|picture| !picture.is_empty());
    let count = contributors
        .clone()
        .map(|p| p.len())
        .min()
        .ok_or(Error::UnusableSample(
            "no eligible roll picture samples for density estimation",
        ))?;
    let mut spans = DVec3::ZERO;
    let mut values = Vec::new();
    for channel in 0..3 {
        values.clear();
        for picture in contributors.clone() {
            if cancelled() {
                return Ok(None);
            }
            values.extend((0..count).map(|i| centre_sample(picture, count, i)[channel]));
        }
        spans[channel] = quantile(&mut values, 0.995);
    }
    Ok((!cancelled()).then_some(spans))
}

/// The statistical fallback and meter share the same ungraded AP1 samples.
/// A signed AP1 channel does not exclude an otherwise usable luminance.
pub(super) fn baseline(
    positives: &[Vec<DVec3>],
    negative: NegativeInput,
    wb: Option<Balance>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<Proposal>, Error> {
    let (wb, counts) = match wb {
        Some(wb) => (wb, vec![0; positives.len()]),
        None => {
            let Some(fallback) = median_wb::estimate(positives, cancelled)? else {
                return Ok(None);
            };
            fallback
        }
    };
    let luminance = (AP1_TO_XYZ * wb_matrix(wb)?).row(1);
    let mut frames = Vec::with_capacity(positives.len());
    let mut medians = Vec::with_capacity(positives.len());
    let mut values = Vec::new();
    for (picture, balance_samples) in positives.iter().zip(counts) {
        if cancelled() {
            return Ok(None);
        }
        values.clear();
        for &positive in picture {
            let y = luminance.dot(positive);
            if !y.is_finite() {
                return Err(Error::NumericalOverflow);
            }
            if y > 0. {
                values.push(y);
            }
        }
        frames.push(FrameStatistics {
            balance_samples,
            exposure_samples: values.len(),
        });
        if !values.is_empty() {
            medians.push(quantile(&mut values, 0.5));
        }
    }
    if medians.is_empty() {
        return Err(Error::UnusableSample(
            "no positive picture samples for roll exposure",
        ));
    }
    let key = quantile(&mut medians, 0.5);
    let limit = crate::processing::MAX_EXPOSURE;
    let exposure = (0.18_f64.log2() - key.log2()).clamp(-limit, limit);
    Ok((!cancelled()).then(|| Proposal {
        negative,
        baseline: FilmBaseline { wb, exposure },
        photos: vec![GradeSettings::default(); positives.len()],
        frames,
    }))
}

#[cfg(test)]
mod tests;
