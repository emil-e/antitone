//! Rank complete rectangles under a single evidence and size objective.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(in super::super) struct Scored {
    pub frame: PictureGeometry,
    pub measured: [bool; 4],
    pub score: f64,
}

fn evaluate(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    extent: Option<[f64; 2]>,
    frame: PictureGeometry,
    eligible: [bool; 4],
) -> Option<Scored> {
    let b = frame.sides.map(Option::unwrap);
    let dimensions = [b[1] - b[0], b[3] - b[2]];
    if dimensions.iter().any(|&n| n <= 0.) {
        return None;
    }
    let exterior = scene.base.as_ref().map(|base| Exterior {
        mean: base.mean,
        spread: base.spread,
        samples: 0,
    });
    let sides = std::array::from_fn::<_, 4, _>(|side| {
        directional::measure(capture, roles, &frame, side, exterior)
    });
    let measured = sides.each_ref().map(Side::measured);
    let evidence = sides
        .iter()
        .enumerate()
        .filter(|(side, _)| eligible[*side])
        .map(|(side, evidence)| {
            let report = evidence.directional.as_ref().unwrap();
            let along = usize::from(side < 2);
            // Integrate over physical span, in units of the camera raster, so
            // shortening the side cannot amplify the remaining supported sites.
            report.objective * dimensions[along] / f64::from(capture.size[along])
        })
        .sum::<f64>();
    let size_cost = extent.map_or(0., |extent| {
        dimensions
            .into_iter()
            .zip(extent)
            .map(|(n, prior)| {
                // Relative deviation trades off against distributed edge support,
                // independent of the capture resolution.
                4. * (n / prior).ln().abs()
            })
            .sum()
    });
    Some(Scored {
        frame,
        measured,
        score: evidence - size_cost,
    })
}

pub(in super::super) fn partial_score(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    observed: &PictureGeometry,
) -> f64 {
    evaluate(
        scene,
        capture,
        roles,
        None,
        camera_envelope(observed),
        observed.sides.map(|side| side.is_some()),
    )
    .map_or(0., |result| result.score)
}

pub(in super::super) struct Cues<'a> {
    pub observed: Option<&'a PictureGeometry>,
    pub lines: &'a [Option<Line>; 4],
    pub evidence: &'a Evidence,
    pub placement: Placement,
}

#[derive(Clone, Copy, Default)]
pub(in super::super) struct Placement {
    pub bands: [Option<[f64; 2]>; 4],
    pub angle: f64,
}

fn probe_positions(span: u32, band: [f64; 2]) -> Vec<f64> {
    let span = f64::from(span);
    let [low, high] = band.map(|x| (x * span).clamp(0.5, span - 0.5));
    let steps = ((high - low).ceil() as usize).clamp(1, 16);
    let mut positions = (0..=steps)
        .map(|i| (low + (high - low) * i as f64 / steps as f64 - 0.5).round() + 0.5)
        .collect::<Vec<_>>();
    positions.dedup();
    positions
}

fn projected_probe(size: [u32; 2], side: usize, position: f64, angle: f64) -> f64 {
    let axis = side / 2;
    let mut point = size.map(|n| f64::from(n) / 2.);
    point[axis] = position;
    project(point, angle)[axis]
}

// Rank possible anchors at a trial angle, against a nominal companion span.
// This limits the pair search without treating an isolated edge score as a measurement.
fn guided_positions(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    cues: &[Vec<&Line>; 4],
    placement: Placement,
    extent: [f64; 2],
    checkpoint: &impl Fn() -> Result<(), String>,
) -> Result<[Vec<f64>; 4], String> {
    let angle = placement.angle;
    let bands = placement.bands;
    let mut center = capture.size.map(|n| f64::from(n) / 2.);
    for (axis, coordinate) in center.iter_mut().enumerate() {
        if let [Some(a), Some(b)] = [bands[2 * axis], bands[2 * axis + 1]] {
            *coordinate = (a[0] + a[1] + b[0] + b[1]) / 4. * f64::from(capture.size[axis]);
        }
    }
    let center = project(center, angle);
    let nominal = PictureGeometry {
        size: capture.size,
        angle,
        sides: std::array::from_fn(|side| {
            let axis = side / 2;
            Some(center[axis] + if side % 2 == 0 { -0.5 } else { 0.5 } * extent[axis])
        }),
    };
    let exterior = scene.base.as_ref().map(|base| Exterior {
        mean: base.mean,
        spread: base.spread,
        samples: 0,
    });
    let mut result = std::array::from_fn(|_| Vec::new());
    for side in 0..4 {
        let axis = side / 2;
        let mut positions: Vec<_> = cues[side]
            .iter()
            .filter_map(|line| native_bound(line, side, capture.size, angle))
            .collect();
        if let Some(band) = bands[side] {
            positions.extend(
                probe_positions(capture.size[axis], band)
                    .into_iter()
                    .map(|p| projected_probe(capture.size, side, p, angle)),
            );
        }
        positions.sort_by(f64::total_cmp);
        positions.dedup();
        let mut ranked = Vec::new();
        for position in positions {
            checkpoint()?;
            let mut probe = nominal.clone();
            probe.sides[side] = Some(position);
            probe.sides[side ^ 1] = Some(
                position
                    + if side % 2 == 0 {
                        extent[axis]
                    } else {
                        -extent[axis]
                    },
            );
            let side_score = directional::measure(capture, roles, &probe, side, exterior);
            ranked.push((side_score.directional.unwrap().objective, position));
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        result[side].extend(ranked.into_iter().take(3).map(|(_, p)| p));
    }
    Ok(result)
}

const REFINE_STEPS: [f64; 3] = [2., 1., 0.5];

fn alternate_angles(angle: f64, extent: [f64; 2]) -> [f64; 6] {
    // One angular step shifts the ends of the longest edge by about half an
    // analysis cell. Use the same angular resolution on different frame formats.
    let step = (1. / extent[0].max(extent[1])).atan().to_degrees();
    [-1., 1., -2., 2., -3., 3.].map(|n| angle + n * step)
}

fn placement_score(trial: &Scored, visible: crate::crop::Crop, source_area_per_cell: f64) -> f64 {
    let [left, right, top, bottom] = trial.frame.sides.map(Option::unwrap);
    let nominal_area = (right - left) * (bottom - top) * source_area_per_cell;
    let retained_area = f64::from(visible.size[0]) * f64::from(visible.size[1]);
    let missing = (1. - retained_area / nominal_area).clamp(0., 1.);
    // Compare placements without pulling an inferred edge inward during fine-tuning.
    // A sliver costs much less than moving a substantial part of the frame off camera.
    trial.score - 24. * missing.powi(2)
}

fn refinement_seeds(trials: Vec<Scored>) -> Vec<Scored> {
    let corners = |s: &Scored| {
        let [l, r, t, b] = s.frame.sides.map(Option::unwrap);
        [[l, t], [r, t], [r, b], [l, b]].map(|point| project(point, -s.frame.angle))
    };
    // Two seeds whose corners are farther apart than both refinement runs can
    // move them should not have to compete for the same two starting slots.
    let reach = REFINE_STEPS.into_iter().sum::<f64>() * 2.;
    let mut ranked = trials.into_iter();
    let mut seeds: Vec<_> = ranked.by_ref().take(2).collect();
    let mut locations: Vec<_> = seeds.iter().map(corners).collect();
    for trial in ranked {
        let position = corners(&trial);
        if locations.iter().all(|other| {
            position
                .iter()
                .zip(other)
                .any(|(a, b)| (0..2).any(|axis| (a[axis] - b[axis]).abs() > reach))
        }) {
            seeds.push(trial);
            locations.push(position);
            if seeds.len() == 4 {
                break;
            }
        }
    }
    seeds
}

pub(in super::super) fn fit(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    Cues {
        observed,
        lines,
        evidence,
        placement,
    }: Cues<'_>,
    source_size: [f64; 2],
    checkpoint: &impl Fn() -> Result<(), String>,
) -> Result<Option<Scored>, String> {
    let scale = [
        f64::from(capture.area.width) / f64::from(capture.size[0]),
        f64::from(capture.area.height) / f64::from(capture.size[1]),
    ];
    let extent = |angle| {
        let axes = model::axis_scales(angle, scale);
        std::array::from_fn::<_, 2, _>(|i| source_size[i] / axes[i])
    };
    let mut poses = observed
        .into_iter()
        .map(|frame| frame.angle)
        .collect::<Vec<_>>();
    for (side, line) in lines.iter().enumerate() {
        if observed.is_some_and(|frame| frame.sides[side].is_some())
            && let Some(line) = line
        {
            let angle = line.physical_angle(side);
            if !poses.contains(&angle) {
                poses.push(angle);
            }
        }
    }
    let key = |frame: &PictureGeometry| {
        (
            frame.angle.to_bits(),
            frame.sides.map(|b| b.unwrap().to_bits()),
        )
    };
    let mut trials = vec![];
    let mut admitted = BTreeSet::new();
    let mut scores = BTreeMap::new();
    let mut test = |frame: PictureGeometry| -> Result<Option<Scored>, String> {
        checkpoint()?;
        // Reuse the rectangle score, not the evidence of the pair that nominated
        // it. Another pair can anchor the same rectangle even if the first cannot.
        Ok(scores
            .entry(key(&frame))
            .or_insert_with(|| {
                evaluate(
                    scene,
                    capture,
                    roles,
                    Some(extent(frame.angle)),
                    frame,
                    [true; 4],
                )
            })
            .clone())
    };
    for angle in poses {
        let prior = extent(angle);
        let bounds: [Option<f64>; 4] = std::array::from_fn(|side| {
            let observed = observed?;
            observed.sides[side]?;
            if angle == observed.angle {
                observed.sides[side]
            } else {
                native_bound(lines[side].as_ref()?, side, capture.size, angle)
            }
        });
        let axis = |i: usize| {
            let [low, high] = [bounds[2 * i], bounds[2 * i + 1]];
            let mut pairs = vec![];
            if let Some(lo) = low {
                pairs.push([lo, lo + prior[i]]);
            }
            if let Some(hi) = high {
                pairs.push([hi - prior[i], hi]);
            }
            if let (Some(lo), Some(hi)) = (low, high) {
                pairs.push([lo, hi]);
                let delta = (hi - lo - prior[i]) / 2.;
                pairs.push([lo + delta, hi - delta]);
            }
            pairs
        };
        for [left, right] in axis(0) {
            for [top, bottom] in axis(1) {
                let frame = PictureGeometry {
                    size: capture.size,
                    angle,
                    sides: [left, right, top, bottom].map(Some),
                };
                if let Some(result) = test(frame)?
                    && admitted.insert(key(&result.frame))
                {
                    trials.push(result);
                }
            }
        }
    }
    // Keep the bounded line detector's weak cues for placement as well as
    // the native observations. Only the completed rectangle can corroborate them.
    let cues: [Vec<&Line>; 4] = std::array::from_fn(|side| {
        let mut cues: Vec<_> = lines[side]
            .iter()
            .chain(&evidence.lines[crate::scan_regions::lines::SIDES[side]])
            .filter(|line| !line.angle_limit_reached && line.fraction() > 0.)
            .collect();
        cues.sort_by(|a, b| {
            (b.fraction() * b.gradient_ratio.ln_1p())
                .total_cmp(&(a.fraction() * a.gradient_ratio.ln_1p()))
        });
        cues.dedup_by(|a, b| {
            a.midpoint_pixel == b.midpoint_pixel && a.angle_degrees == b.angle_degrees
        });
        cues
    });
    let mut placed = trials
        .iter()
        .any(|trial| visible_crop(capture.area, &trial.frame).is_some());
    let mut adjacent_trial = |angle, [vertical, horizontal]: [usize; 2], [x, y]: [f64; 2]| {
        let [width, height] = extent(angle);
        let left = if vertical == 0 { x } else { x - width };
        let top = if horizontal == 2 { y } else { y - height };
        let frame = PictureGeometry {
            size: capture.size,
            angle,
            sides: [left, left + width, top, top + height].map(Some),
        };
        if let Some(result) = test(frame)?
            && result.measured[vertical]
            && result.measured[horizontal]
            && visible_crop(capture.area, &result.frame).is_some()
        {
            if admitted.insert(key(&result.frame)) {
                trials.push(result);
            }
            return Ok::<bool, String>(true);
        }
        Ok(false)
    };
    for vertical in 0..2 {
        for horizontal in 2..4 {
            for v in &cues[vertical] {
                for h in &cues[horizontal] {
                    let angle = (v.physical_angle(vertical) + h.physical_angle(horizontal)) / 2.;
                    if let (Some(x), Some(y)) = (
                        native_bound(v, vertical, capture.size, angle),
                        native_bound(h, horizontal, capture.size, angle),
                    ) {
                        placed |= adjacent_trial(angle, [vertical, horizontal], [x, y])?;
                    }
                }
            }
        }
    }

    let needs_placement = (0..2).any(|axis| {
        observed.is_none_or(|f| f.sides[2 * axis..=2 * axis + 1].iter().all(Option::is_none))
    });
    if needs_placement && placement.bands.iter().any(Option::is_some) {
        let mut guide = |angle| {
            let positions = guided_positions(
                scene,
                capture,
                roles,
                &cues,
                Placement { angle, ..placement },
                extent(angle),
                checkpoint,
            )?;
            let mut placed = false;
            for vertical in 0..2 {
                for horizontal in 2..4 {
                    for &x in &positions[vertical] {
                        for &y in &positions[horizontal] {
                            placed |= adjacent_trial(angle, [vertical, horizontal], [x, y])?;
                        }
                    }
                }
            }
            Ok::<bool, String>(placed)
        };
        placed |= guide(placement.angle)?;
        if !placed {
            for angle in alternate_angles(placement.angle, extent(placement.angle)) {
                guide(angle)?;
            }
        }
    }
    let source_area_per_cell = scale[0] * scale[1];
    let mut ranked: Vec<_> = trials
        .into_iter()
        .filter_map(|trial| {
            let visible = visible_crop(capture.area, &trial.frame)?;
            Some((
                placement_score(&trial, visible, source_area_per_cell),
                trial,
            ))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let seeds = refinement_seeds(ranked.into_iter().map(|(_, trial)| trial).collect());
    let mut best = None;
    // Fine-tune the physical rectangle against its edges and size prior. The
    // coverage preference compares the resulting placements, not individual sides.
    for mut result in seeds {
        for step in REFINE_STEPS {
            for side in 0..4 {
                let centre = result.frame.sides[side].unwrap();
                for offset in [-step, step] {
                    let mut frame = result.frame.clone();
                    frame.sides[side] = Some(centre + offset);
                    if let Some(candidate) = test(frame)?
                        && candidate.score > result.score
                        && visible_crop(capture.area, &candidate.frame).is_some()
                    {
                        result = candidate;
                    }
                }
            }
        }
        let visible =
            visible_crop(capture.area, &result.frame).expect("refinement keeps a usable crop");
        let score = placement_score(&result, visible, source_area_per_cell);
        if best.as_ref().is_none_or(|(best, _)| score > *best) {
            best = Some((score, result));
        }
    }
    Ok(best.map(|(_, result)| result))
}
