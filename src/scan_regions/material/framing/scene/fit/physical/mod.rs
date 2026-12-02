//! Roll-conditioned physical frame explanations, not arbitrary line assemblies.
use super::measurement::Pair;
use super::*;
#[cfg(test)]
use model::Band;
use model::{Exterior, Material, Template, median};
use neighbors::Neighbor;
use perimeter::Side;

#[cfg(test)]
mod color_tests;
#[cfg(test)]
mod coverage_tests;
mod directional;
#[cfg(test)]
mod directional_controls;
#[cfg(test)]
mod directional_tests;
#[cfg(test)]
mod geometry_tests;
#[cfg(test)]
mod limit_tests;
mod model;
mod neighbors;
pub(super) mod objective;
mod perimeter;
#[cfg(test)]
pub(super) mod rigid;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod weak_fixtures;
#[cfg(test)]
mod weak_tests;

// The rigid comparison requires available picture material as well as a nominal pose.
#[cfg(test)]
fn eligible_with(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    frame: &PictureGeometry,
    template: Option<&Template>,
    light: &light::ExteriorLight,
) -> Result<[Side; 4], &'static str> {
    if template.is_some_and(|template| !template.compatible(frame)) {
        return Err("roll_geometry");
    }
    let bootstrap = scene.base.as_ref().map(|base| Exterior {
        mean: base.mean,
        spread: base.spread,
        samples: 0,
    });
    let sides = std::array::from_fn(|side| {
        directional::measure(
            capture,
            roles,
            frame,
            side,
            template.and_then(|t| t.exterior[side]).or(bootstrap),
        )
    });
    if sides.iter().any(|side| side.contradiction) {
        return Err("perimeter_contradiction");
    }
    let axes: Vec<_> = sides
        .iter()
        .filter(|side| side.neighbor_required)
        .filter_map(|side| side.neighbor.as_ref().map(|n| n.axis))
        .collect();
    if axes.iter().any(|axis| Some(axis) != axes.first()) {
        return Err("incompatible_neighbor_axes");
    }
    if light.intersects(frame) {
        return Err("physical_film_cut");
    }
    let visible = restricted(frame, holder_limits(scene, frame.angle));
    let Some(crop) = visible_crop(capture.area, &visible) else {
        return Err("no_visible_picture");
    };
    if nonfilm_fraction(capture, roles, crop) > 0.02 {
        return Err("visible_nonfilm");
    }
    Ok(sides)
}

/// Qualify a nominal frame pose independently of how much film is available.
/// Nonfilm can censor an unmeasured side, but cannot supply a picture measurement.
fn nominal_with(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    frame: &PictureGeometry,
    template: Option<&Template>,
) -> Result<(Crop, [Side; 4]), &'static str> {
    if template.is_some_and(|template| !template.compatible(frame)) {
        return Err("roll_geometry");
    }
    let bootstrap = scene.base.as_ref().map(|base| Exterior {
        mean: base.mean,
        spread: base.spread,
        samples: 0,
    });
    let sides = std::array::from_fn(|side| {
        directional::measure(
            capture,
            roles,
            frame,
            side,
            template.and_then(|t| t.exterior[side]).or(bootstrap),
        )
    });
    if sides.iter().any(|side| {
        side.directional
            .as_ref()
            .is_some_and(|report| report.contradiction)
    }) {
        return Err("perimeter_contradiction");
    }
    let axes: Vec<_> = sides
        .iter()
        .filter(|side| side.neighbor_required)
        .filter_map(|side| side.neighbor.as_ref().map(|n| n.axis))
        .collect();
    if axes.iter().any(|axis| Some(axis) != axes.first()) {
        return Err("incompatible_neighbor_axes");
    }
    let crop = visible_crop(capture.area, frame).ok_or("no_visible_picture")?;
    Ok((crop, sides))
}

pub(super) fn observe_native(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    baseline: &Areas,
) -> Option<PictureGeometry> {
    let frame = observed_geometry(baseline)?;
    if frame.sides.iter().all(Option::is_none) {
        return None;
    }
    // Perimeter stations need finite companion spans. Missing sides use only the
    // available camera envelope for assessment; they remain absent in the returned
    // observation and cannot become measured edges or dimension donors.
    let assessment = camera_envelope(&frame);
    let (_, sides) = nominal_with(scene, capture, roles, &assessment, None).ok()?;
    let observed = PictureGeometry {
        sides: std::array::from_fn(|side| frame.sides[side].filter(|_| sides[side].measured())),
        ..frame
    };
    // A lone bright transition can be film termination rather than a picture edge.
    // Multiple credible sides tie the partial observation to a frame.
    (observed.sides.iter().filter(|side| side.is_some()).count() >= 2).then_some(observed)
}

fn camera_envelope(frame: &PictureGeometry) -> PictureGeometry {
    let [w, h] = frame.size.map(f64::from);
    let camera = [[0., 0.], [w, 0.], [w, h], [0., h]].map(|p| project(p, frame.angle));
    let sides = std::array::from_fn(|side| {
        frame.sides[side].or_else(|| {
            let values = camera.iter().map(|p| p[side / 2]);
            Some(if side.is_multiple_of(2) {
                values.fold(f64::INFINITY, f64::min)
            } else {
                values.fold(f64::NEG_INFINITY, f64::max)
            })
        })
    });
    PictureGeometry {
        sides,
        ..frame.clone()
    }
}

/// Censoring is an inference from photo-compatible continuation at the camera limit,
/// never a measured edge or an observation from which to learn dimensions.
pub(super) fn camera_censoring(
    capture: &Capture,
    roles: &[Role],
    frame: &PictureGeometry,
) -> [bool; 4] {
    std::array::from_fn(|side| {
        if frame.sides[side].is_some() {
            return false;
        }
        let mut positive = 0;
        let mut blocks = [false; 4];
        for station in 0..64 {
            let along =
                (station as f64 + 0.5) / 64. * f64::from(capture.size[usize::from(side < 2)]);
            let edge = if side.is_multiple_of(2) {
                0.5
            } else {
                f64::from(capture.size[usize::from(side >= 2)]) - 0.5
            };
            let point = if side < 2 {
                [edge, along]
            } else {
                [along, edge]
            };
            if !in_hypothesis(point, frame, None) {
                continue;
            }
            // A disconnected strip at the camera edge may be another frame/material;
            // edge darkness alone cannot establish continuation into this picture.
            let continuing = [0., 2., 4.].into_iter().all(|depth| {
                let mut probe = point;
                probe[usize::from(side >= 2)] += if side.is_multiple_of(2) {
                    depth
                } else {
                    -depth
                };
                in_hypothesis(probe, frame, None)
                    && role_at(capture, roles, probe)
                        .is_some_and(|(role, _)| role == Role::AttenuatedCompatible)
            });
            if continuing {
                positive += 1;
                blocks[station / 16] = true;
            }
        }
        // Bounded distributed support follows the directional station/block baseline;
        // this is not a calibrated probability that an unobserved boundary is outside.
        positive >= 12 && blocks.into_iter().filter(|v| *v).count() >= 3
    })
}

#[cfg(test)]
fn make_choice(
    frame: PictureGeometry,
    crop: Crop,
    sides: &[Side; 4],
    measured: [bool; 4],
    band: Option<[f64; 2]>,
    method: &'static str,
    capture: &Capture,
) -> Choice {
    let inferred = measured.map(|value| !value);
    let source_clipped = frame.frame(capture.area).is_none_or(|quad| {
        Areas::coverage(quad).map_or(true, |coverage| coverage.bounds(capture.area).is_err())
    });
    Choice {
        method,
        physical: frame,
        measured,
        inferred,
        crop,
        support: std::array::from_fn(|side| sides[side].support.clone()),
        pooled: std::array::from_fn(|side| sides[side].pooled.clone()),
        inferred_band_raster: band,
        source_clipped,
        outside_base_score: sides.iter().map(Side::score).sum(),
        signal_score: sides
            .iter()
            .filter_map(|side| side.pooled.as_ref())
            .map(|p| p.rank_signal)
            .sum(),
    }
}

#[cfg(test)]
fn ranked_locations(
    capture: &Capture,
    roles: &[Role],
    target: &Target<'_>,
    template: &Template,
    pose: f64,
) -> [Vec<(f64, f64)>; 4] {
    let prior = template.frame(pose);
    let native = candidate_locations(capture, target.evidence, &target.lines, pose);
    std::array::from_fn(|side| {
        let Band { center, radius } = template.search_band(pose, side);
        let mut locations: Vec<f64> = native[side]
            .iter()
            .flatten()
            .map(|(bound, _)| *bound)
            .filter(|value| (*value - center).abs() <= radius)
            .take(8)
            .collect();
        let count = (2. * radius).ceil().min(32.) as usize;
        for index in 0..=count {
            let bound = (center - radius + 2. * radius * index as f64 / count.max(1) as f64 - 0.5)
                .round()
                + 0.5;
            if !locations.iter().any(|value| (*value - bound).abs() < 0.25) {
                locations.push(bound);
            }
        }
        let mut ranked = vec![];
        for value in locations {
            let mut trial = prior.clone();
            trial.sides[side] = Some(value);
            // Rank the cue at nominal size; only the completed frame qualifies an anchor.
            let extent = prior.sides[side ^ 1].unwrap() - prior.sides[side].unwrap();
            trial.sides[side ^ 1] = Some(value + extent);
            let support =
                directional::measure(capture, roles, &trial, side, template.exterior[side]);
            ranked.push((
                value,
                support.score() - (value - center).abs() / radius.max(1.) * 0.1,
            ));
        }
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked
    })
}
