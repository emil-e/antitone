use crate::adjustment_layers::AdjustmentLayerSettings;
use glam::{DMat3, DVec3};

use crate::{
    Error,
    color::{AP1_TO_XYZ, Balance, neutral_wb, wb_matrix},
    processing::{
        Calibration, FilmBaseline, FilmInterpretation, InputInterpretation, Inversion,
        NegativeInput, exposure_multiplier, log_ratio,
    },
    sampling,
    source::validate_camera_matrix,
};

mod gamma;
mod gi;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub mod gpu;
mod grayness;
mod model;
#[cfg(feature = "raw")]
pub mod scalar;

#[cfg(any(
    all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ),
    test
))]
mod anchor_spans;
#[cfg(any(
    all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ),
    test
))]
mod median_wb;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) use median_wb::semantic_refit;

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub use anchor_spans::balance_from_anchors;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub use anchor_spans::estimate_anchors;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use anchor_spans::grade_anchors;
pub use gi::{SpatialFrameSamples, SpatialSamples, estimate_spatial};

/// Current spatial evidence resolution, independent of output/rendering resolution.
pub const GRAYNESS_LONG_EDGE: usize = 512;

pub(crate) use model::ForwardModel;
use model::SampleBatch;

pub const MAX_SAMPLES_PER_FRAME: usize = 8192;
const BALANCE_SAMPLES_PER_FRAME: usize = 2048;
const MIN_ANCHOR_LOG_SPAN: f64 = 1e-6;

#[cfg(feature = "raw")]
#[derive(Debug, Default)]
pub struct AnalysisSamples {
    pub pixels: Vec<DVec3>,
    #[cfg(all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub positions: Vec<[u32; 2]>,
    pub attempted: usize,
}

/// Original, eligible camera pixels with their photograph's camera mapping.
/// A frame may lack either kind of sample. Individual estimators declare their support needs.
#[derive(Debug, Clone, Copy)]
pub struct FrameSamples<'a> {
    pub camera_to_ap1: DMat3,
    pub film: &'a [DVec3],
    pub picture: &'a [DVec3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameStatistics {
    pub film_samples: usize,
    pub picture_samples: usize,
    pub balance_eligible: usize,
    pub balance_samples: usize,
    pub exposure_samples: usize,
    pub grayness: Option<GraynessStatistics>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraynessStatistics {
    pub gamma_samples: usize,
    pub wb_samples: usize,
    pub wb_rejection: Option<String>,
}

/// A transient proposal, not an installed grade.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    pub negative: NegativeInput,
    pub baseline: FilmBaseline,
    pub photos: Vec<AdjustmentLayerSettings>,
    pub frames: Vec<FrameStatistics>,
}

fn check_samples(pixels: &[DVec3]) -> Result<(), Error> {
    if pixels.len() > MAX_SAMPLES_PER_FRAME {
        return Err(Error::InvalidParameter(
            "roll analysis sample budget exceeded",
        ));
    }
    for p in pixels {
        for (channel, value) in p.to_array().into_iter().enumerate() {
            if !value.is_finite() {
                return Err(Error::NonFinitePixel { channel });
            }
        }
    }
    Ok(())
}

fn quantile(values: &mut [f64], fraction: f64) -> f64 {
    values.sort_unstable_by(f64::total_cmp);
    let at = (values.len() - 1) as f64 * fraction;
    let low = at.floor() as usize;
    let high = at.ceil() as usize;
    // Weighted form avoids overflowing a finite median's intermediate sum.
    values[low] * (1. - (at - low as f64)) + values[high] * (at - low as f64)
}

fn centre_sample<T: Copy>(pixels: &[T], count: usize, i: usize) -> T {
    pixels[(2 * i + 1) * pixels.len() / (2 * count)]
}

/// Estimate an initial roll grade without changing caller state. Capture,
/// material and geometry remain sampling obligations.
/// Cancellation returns no proposal; every frame must supply picture statistics.
pub fn estimate(
    frames: &[FrameSamples<'_>],
    current: impl Into<InputInterpretation>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<Option<Proposal>, Error> {
    Ok(
        estimate_with_model(frames, current, &mut model::ScalarReference, &mut cancelled)?
            .map(|seed| seed.proposal),
    )
}

struct SeedEstimate {
    proposal: Proposal,
    density_spans: DVec3,
}

fn estimate_references(
    frames: &[FrameSamples<'_>],
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<(Calibration, DVec3)>, Error> {
    if frames.is_empty() {
        return Err(Error::UnusableSample("empty analysis roll"));
    }
    let mut film = Vec::new();
    for frame in frames {
        if cancelled() {
            return Ok(None);
        }
        check_samples(frame.film)?;
        film.extend_from_slice(frame.film);
    }
    let Some(dmax) = estimate_dmax(frames, cancelled)? else {
        return Ok(None);
    };
    let dmin = sampling::roll_dmin(&film)?;
    Ok(Some((Calibration { dmin }, density_spans(dmin, dmax)?)))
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
        check_samples(frame.picture)?;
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

fn estimate_with_model(
    frames: &[FrameSamples<'_>],
    current: impl Into<InputInterpretation>,
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<SeedEstimate>, Error> {
    if cancelled() {
        return Ok(None);
    }
    let matrices: Vec<_> = frames.iter().map(|f| f.camera_to_ap1).collect();
    for &matrix in &matrices {
        validate_camera_matrix(matrix)?;
    }
    let InputInterpretation::Film(FilmInterpretation::Negative {
        response,
        gamma,
        gamma_balance: balance,
        ..
    }) = current.into()
    else {
        return Err(Error::InvalidParameter(
            "roll analysis requires a negative input",
        ));
    };
    let Some((calibration, density_spans)) = estimate_references(frames, cancelled)? else {
        return Ok(None);
    };
    let current = NegativeInput {
        calibration,
        response,
        gamma,
        gamma_balance: balance,
    };
    current.channel_gammas()?;
    let initial = NegativeInput {
        gamma_balance: Balance::default(),
        ..current
    };
    let picture_batch = SampleBatch::new(frames.iter().map(|frame| frame.picture));
    let mut eligible: Vec<Vec<DVec3>> = frames.iter().map(|_| Vec::new()).collect();
    if !picture_batch.read(model, initial, cancelled, |frame, sample, positive| {
        let y = (AP1_TO_XYZ * (matrices[frame] * positive)).y;
        if !y.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        if positive.min_element() > 0. && y > 0. {
            eligible[frame].push(frames[frame].picture[sample]);
        }
        Ok(())
    })? {
        return Ok(None);
    }
    if eligible.iter().any(Vec::is_empty) {
        return Err(Error::UnusableSample(
            "analysis frame has no positive balance samples",
        ));
    }
    let balance_count = eligible
        .iter()
        .map(Vec::len)
        .min()
        .unwrap()
        .min(BALANCE_SAMPLES_PER_FRAME);
    let selected: Vec<Vec<_>> = eligible
        .iter()
        .map(|p| {
            (0..balance_count)
                .map(|i| centre_sample(p, balance_count, i))
                .collect()
        })
        .collect();
    let Some(balance) = gamma::fit_with_model(
        current,
        density_spans,
        &matrices,
        &selected,
        model,
        cancelled,
    )?
    else {
        return Ok(None);
    };
    let negative = NegativeInput {
        gamma_balance: balance,
        ..initial
    };
    let selected_batch = SampleBatch::new(selected.iter().map(Vec::as_slice));
    let mut means = vec![DVec3::ZERO; selected.len()];
    if !selected_batch.read(model, negative, cancelled, |frame, _, positive| {
        means[frame] += positive;
        Ok(())
    })? {
        return Ok(None);
    }
    for ((mean, group), matrix) in means.iter_mut().zip(&selected_batch.groups).zip(&matrices) {
        *mean /= group.len() as f64;
        if !mean.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        *mean = *matrix * *mean;
    }
    let mut roll = FilmBaseline {
        wb: neutral_wb(sampling::mean(&means)?)?,
        ..FilmBaseline::default()
    };
    let Some((exposure, exposure_counts)) = meter(
        &picture_batch,
        negative,
        &matrices,
        roll.wb,
        model,
        cancelled,
    )?
    else {
        return Ok(None);
    };

    let mut statistics = Vec::with_capacity(frames.len());
    for (index, frame) in frames.iter().enumerate() {
        if cancelled() {
            return Ok(None);
        }
        statistics.push(FrameStatistics {
            film_samples: frame.film.len(),
            picture_samples: frame.picture.len(),
            balance_eligible: eligible[index].len(),
            balance_samples: balance_count,
            exposure_samples: exposure_counts[index],
            grayness: None,
        });
    }
    roll.exposure = exposure;
    let photos = vec![AdjustmentLayerSettings::default(); frames.len()];
    if cancelled() {
        return Ok(None);
    }
    Ok(Some(SeedEstimate {
        proposal: Proposal {
            negative,
            baseline: roll,
            photos,
            frames: statistics,
        },
        density_spans,
    }))
}

fn meter(
    picture: &SampleBatch,
    negative: NegativeInput,
    matrices: &[DMat3],
    wb: Balance,
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<(f64, Vec<usize>)>, Error> {
    let metered = meter_exposure(picture, negative, matrices, wb, model, cancelled)?;
    if let Some((ev, _)) = &metered {
        exposure_multiplier(*ev)?;
    }
    Ok(metered)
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
