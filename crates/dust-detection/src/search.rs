//! Reduce uncorrected camera light to grouped source-space suggestions ready for review.

use crate::strand::{self, BATCH, CONTEXT_SIDE, LOCAL_FEATURES, LOCAL_SIDE, Predictor};
use crate::{CALIBRATED_SCORE, Suggestion, photo::Photo, rank};
use antitone::{
    evaluation::Context,
    geometry::{Composition, SourceRegion},
    gpu::submission::Queue,
    repair::{RepairMask, fit_defect_mask},
    source_recipe::SourcePixels,
};
use antitone_dinov2::Encoder;
use rayon::prelude::*;
use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
};

mod models;
mod outline;
pub use outline::Outline;

const MIN_SCORE: f64 = cutoff(100.);

const fn cutoff(sensitivity: f64) -> f64 {
    if sensitivity <= 50. {
        CALIBRATED_SCORE + (50. - sensitivity) * 0.04
    } else {
        CALIBRATED_SCORE - (sensitivity - 50.) * 0.09
    }
}

#[derive(Debug, PartialEq)]
pub struct SuggestionGroup {
    pub point: [u32; 2],
    pub members: Vec<[u32; 2]>,
    pub mask: Option<RepairMask>,
    pub outline: Outline,
    /// Absent for groups admitted by the fixed strand cutoff.
    pub spot_score: Option<f64>,
}

impl SuggestionGroup {
    pub fn visible_at(&self, sensitivity: f64) -> bool {
        self.spot_score
            .is_none_or(|score| score >= cutoff(sensitivity))
    }
}

/// A clone keeps the same model cache alive for outstanding searches.
#[derive(Clone)]
pub struct FindDust {
    encoder: &'static Encoder,
    models: Arc<OnceLock<models::Models>>,
}

impl FindDust {
    pub fn new(encoder: &'static Encoder) -> Self {
        Self {
            encoder,
            models: Arc::new(OnceLock::new()),
        }
    }

    fn models(&self) -> &models::Models {
        self.models
            .get_or_init(|| models::Models::load(self.encoder))
    }

    /// Search captured source pixels, returning the review order at all sensitivities.
    /// Fitted masks are unpadded; display outlines are derived separately.
    pub fn find(
        &self,
        source: &impl SourcePixels,
        context: &Context,
        queue: &Queue,
        composition: Composition,
        repaired: &[RepairMask],
        cancelled: impl Fn() -> bool + Sync,
    ) -> Result<Vec<SuggestionGroup>, String> {
        let photo = Photo::new(source, context, queue, &cancelled)?;
        let area = photo.area();
        if composition.area() != area {
            return Err("Dust search and captured source have different frames".into());
        }
        let nomination = photo.nominate(corners(composition)?)?;
        if nomination.candidates.is_empty() {
            return Ok(vec![]);
        }
        let margins = strand::scores(
            self.models(),
            &nomination,
            |origin, size| photo.relative(origin, size),
            &cancelled,
        )?;
        let candidates = nomination.candidates;
        let spots = rank(&candidates, MIN_SCORE);
        let strands = candidates
            .iter()
            .zip(margins)
            .filter(|&(_, margin)| margin > 0.)
            .map(|(candidate, margin)| (candidate.point, margin))
            .collect();
        let order = ranked_locations(&spots, strands);
        group(&order, area, repaired, &cancelled, |seed| {
            fit_defect_mask(area, seed, |region, values| {
                let pixels = photo.read(region)?;
                for (value, rgb) in values.iter_mut().zip(pixels) {
                    *value = rgb[..3]
                        .iter()
                        .map(|&v| f64::from(v).max(1e-8).ln() as f32)
                        .sum::<f32>()
                        / 3.;
                }
                Ok(())
            })
        })
    }

    /// Exercise all embedded strand models without developing a source.
    pub fn check_runtime(&self) -> Result<(), String> {
        let models = self.models();
        let local = models.local(vec![0; 3 * LOCAL_SIDE * LOCAL_SIDE], 1)?;
        let detail = models.embed(vec![0.; BATCH * 3 * CONTEXT_SIDE * CONTEXT_SIDE])?;
        let context = models.embed(vec![0.; BATCH * 3 * CONTEXT_SIDE * CONTEXT_SIDE])?;
        models.verify(local[..LOCAL_FEATURES].to_vec(), detail, context, 1)?;
        Ok(())
    }
}

fn corners(composition: Composition) -> Result<[[f64; 2]; 4], String> {
    Ok(composition
        .crop()
        .coverage()
        .map_err(|error| error.to_string())?
        .corners()
        .map(|point| point.0))
}

type RankedLocation = ([u32; 2], Option<f64>);

fn ranked_locations(
    spots: &[Suggestion],
    mut strands: Vec<([u32; 2], f64)>,
) -> Vec<RankedLocation> {
    strands.sort_by(|(_, a), (_, b)| b.total_cmp(a));
    let (default, weaker) = spots.split_at(spots.partition_point(|s| s.score >= CALIBRATED_SCORE));
    let strand_points: HashSet<_> = strands.iter().map(|(point, _)| *point).collect();
    let spot_entry = |s: &Suggestion| {
        (
            s.point,
            (!strand_points.contains(&s.point)).then_some(s.score),
        )
    };

    // Preserve calibrated representatives; weaker spots can join but never replace them.
    default
        .iter()
        .map(&spot_entry)
        .chain(strands.into_iter().map(|(point, _)| (point, None)))
        .chain(weaker.iter().map(spot_entry))
        .collect()
}

fn join_group(groups: &mut [SuggestionGroup], point: [u32; 2], spot_score: Option<f64>) -> bool {
    let Some(rep) = groups
        .iter_mut()
        .find(|group| group.mask.as_ref().is_some_and(|mask| mask.contains(point)))
    else {
        return false;
    };
    if spot_score.is_none() {
        rep.spot_score = None;
    }
    rep.members.push(point);
    true
}

// Bound both concurrent fit windows (up to a megapixel each) and speculative work.
const FIT_BATCH: usize = 4;

fn group(
    order: &[RankedLocation],
    area: SourceRegion,
    repaired: &[RepairMask],
    cancelled: impl Fn() -> bool + Sync,
    fit: impl Fn([u32; 2]) -> Result<Option<RepairMask>, String> + Sync,
) -> Result<Vec<SuggestionGroup>, String> {
    let mut seen = HashSet::new();
    let mut groups = Vec::new();
    let mut pending = Vec::with_capacity(FIT_BATCH);
    let mut fits = Vec::with_capacity(FIT_BATCH);
    for batch in order.chunks(FIT_BATCH) {
        for &(relative, score) in batch {
            if cancelled() {
                return Err("Cancelled".into());
            }
            if !seen.insert(relative) {
                continue;
            }
            let point = [relative[0] + area.x, relative[1] + area.y];
            if repaired.iter().any(|mask| mask.contains(point))
                || join_group(&mut groups, point, score)
            {
                continue;
            }
            pending.push((point, score));
        }

        pending
            .par_iter()
            .map(|&(point, _)| {
                if cancelled() {
                    return Err("Cancelled".into());
                }
                fit(point)
            })
            .collect_into_vec(&mut fits);

        // Earlier representatives in this batch can claim a point too. Only use
        // a speculative fit (or its error) if the point becomes a representative.
        let first_new = groups.len();
        for ((point, spot_score), fit) in pending.drain(..).zip(fits.drain(..)) {
            if cancelled() {
                return Err("Cancelled".into());
            }
            if join_group(&mut groups[first_new..], point, spot_score) {
                continue;
            }
            let mask = fit?;
            groups.push(SuggestionGroup {
                point,
                spot_score,
                members: vec![point],
                outline: Outline::from_mask(mask.as_ref()),
                mask,
            });
        }
    }

    if groups.iter().any(|group| {
        let [x, y] = group.point;
        group.spot_score.is_some_and(|score| !score.is_finite())
            || x < area.x
            || y < area.y
            || x >= area.right()
            || y >= area.bottom()
    }) {
        return Err("Invalid detector patch".into());
    }
    Ok(groups)
}

#[cfg(test)]
mod tests;
