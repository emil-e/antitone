//! Translate active-relative nominees to source-space review items.
use super::*;
use crate::editor::ml::strand::StrandModels;
use antitone_dust_detection::strand;
use std::collections::HashSet;

pub(super) struct Finding {
    pub point: [u32; 2],
    pub spot_score: Option<f64>,
    pub members: Vec<[u32; 2]>,
    pub mask: Option<RepairMask>,
    pub outline: Outline,
}

pub(super) fn find(
    models: &StrandModels,
    source: &crate::scan::DevelopedSource,
    composition: crate::geometry::Composition,
    repaired: &[RepairMask],
    cancel: &Cancellation,
) -> Result<Vec<Finding>, String> {
    let (candidates, crop) = cells::nominate(source, composition, cancel)?;
    let area = source.area();
    if candidates.is_empty() {
        return Ok(vec![]);
    }

    let camera = source.camera_image().map_err(|e| e.to_string())?;
    let predictor = models.load()?;
    let margins = strand::scores(
        predictor.as_ref(),
        [area.width, area.height],
        crop,
        &candidates,
        |[x, y]| {
            camera
                .pixel(area.x + x, area.y + y)
                .map(|rgb| rgb.to_array())
                .map_err(|e| e.to_string())
        },
        || cancel.is_cancelled(),
    )?;
    let mut strands: Vec<_> = candidates
        .iter()
        .zip(margins)
        .filter(|(_, m)| *m > 0.)
        .collect();
    strands.sort_by(|(_, a), (_, b)| b.total_cmp(a));
    let spots = antitone_dust_detection::rank(&candidates, MIN_SCORE);
    let (default, weaker) = spots.split_at(spots.partition_point(|s| s.score >= CALIBRATED_SCORE));
    let strand_points: HashSet<_> = strands.iter().map(|(c, _)| c.point).collect();
    let spot_entry = |s: &antitone_dust_detection::Suggestion| {
        (
            s.point,
            (!strand_points.contains(&s.point)).then_some(s.score),
        )
    };
    // Keep the calibrated list's representatives; weaker spots can join but never replace them.
    let order = default
        .iter()
        .map(spot_entry)
        .chain(strands.iter().map(|(c, _)| (c.point, None)))
        .chain(weaker.iter().map(spot_entry));
    let mut seen = HashSet::new();
    let mut items: Vec<Finding> = Vec::new();
    for (relative, spot_score) in order {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        if !seen.insert(relative) {
            continue;
        }
        let point = [relative[0] + area.x, relative[1] + area.y];
        if repaired.iter().any(|m| m.contains(point)) {
            continue;
        }
        if let Some(rep) = items
            .iter_mut()
            .find(|f| f.mask.as_ref().is_some_and(|m| m.contains(point)))
        {
            if spot_score.is_none() {
                rep.spot_score = None;
            }
            rep.members.push(point);
            continue;
        }
        let mask = crate::dust_repair::fit_defect_mask(area, point, |[x, y]| {
            camera.pixel(x, y).map_or(f32::NAN, |rgb| {
                rgb.to_array()
                    .iter()
                    .map(|v| v.max(1e-8).ln() as f32)
                    .sum::<f32>()
                    / 3.
            })
        });
        items.push(Finding {
            point,
            spot_score,
            members: vec![point],
            outline: mask.as_ref().map(outline::around).unwrap_or_default(),
            mask,
        });
    }
    Ok(items)
}
