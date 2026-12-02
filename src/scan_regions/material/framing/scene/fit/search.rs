//! Compare roll-wide colour and size hypotheses after posing their frames.
use super::*;
use crate::{
    project::SourceId,
    spatial_metadata::{Boundary, CommonSize, Region, SourceRegions},
};

pub(super) struct Search<'a> {
    pub captures: &'a [Capture],
    pub evidence: &'a [Evidence],
    pub baselines: &'a [Areas],
    pub lines: &'a [[Option<Line>; 4]],
    pub workers: &'a SpatialWorkers,
}

struct Observation {
    region: Option<Region>,
    target_geometry: Option<PictureGeometry>,
    lines: [Option<Line>; 4],
}

struct Solution {
    size: CommonSize,
    pictures: Vec<Option<Region>>,
    objective: f64,
}

struct Explanation {
    base: Option<Base>,
    trial: usize,
    native: Vec<Option<Region>>,
    solution: Solution,
}

impl Search<'_> {
    pub(super) fn run(
        &self,
        scene: &mut Scene,
        candidates: Vec<Base>,
        sources: &mut [SourceRegions],
        checkpoint: &(impl Fn() -> Result<(), String> + Sync),
    ) -> Result<CommonSize, String> {
        let mut best: Option<Explanation> = None;
        let mut trial_count = 0;
        let mut bases = vec![scene.base.clone()];
        for candidate in candidates.into_iter().map(Some) {
            if !bases.contains(&candidate) {
                bases.push(candidate);
            }
        }
        for (index, base) in bases.into_iter().enumerate() {
            checkpoint()?;
            scene.base = base.clone();
            let started = std::time::Instant::now();
            let roles = self.workers.map(self.captures, |capture| {
                checkpoint()?;
                Ok::<_, String>(scene.roles(capture))
            })?;
            let observations = self.observe(scene, &roles, checkpoint)?;
            log::debug!(seconds = started.elapsed().as_secs_f64(), base = index; "framing native pass");
            for (source, observation) in sources.iter_mut().zip(&observations) {
                source.observation = observation.region.clone();
            }
            let capture = &self.captures[0];
            let pitch = [
                f64::from(capture.area.width) / f64::from(capture.size[0]),
                f64::from(capture.area.height) / f64::from(capture.size[1]),
            ];
            let sizes = size_hypotheses(sources, pitch);
            let placement = roll_placement(self.captures, &observations);
            for size in sizes {
                checkpoint()?;
                let solution =
                    self.pose(scene, &roles, &observations, placement, size, checkpoint)?;
                trial_count += 1;
                log::debug!(trial = trial_count, base = index, dimensions:? = solution.size.extent, score = solution.objective; "framing hypothesis");
                if best
                    .as_ref()
                    .is_none_or(|b| solution.objective > b.solution.objective)
                {
                    best = Some(Explanation {
                        base: base.clone(),
                        trial: trial_count,
                        native: observations.iter().map(|row| row.region.clone()).collect(),
                        solution,
                    });
                }
            }
        }
        let best = best.expect("the baseline always supplies a size hypothesis");
        log::debug!(hypotheses = trial_count, trial = best.trial, score = best.solution.objective; "framing search result");

        scene.base = best.base;
        for ((source, observation), picture) in sources
            .iter_mut()
            .zip(best.native)
            .zip(best.solution.pictures)
        {
            source.observation = observation;
            source.picture = picture;
        }
        Ok(best.solution.size)
    }

    fn observe(
        &self,
        scene: &Scene,
        roll_roles: &[Vec<Role>],
        checkpoint: &(impl Fn() -> Result<(), String> + Sync),
    ) -> Result<Vec<Observation>, String> {
        self.workers.map(0..self.captures.len(), |index| {
            checkpoint()?;
            let capture = &self.captures[index];
            let roles = &roll_roles[index];
            let (native, mut lines) = native_observation(
                scene,
                capture,
                roles,
                &self.baselines[index],
                self.lines[index].clone(),
                checkpoint,
            )?;
            let mut target_geometry = None;
            let region = if let Some(mut frame) = native {
                for (side, line) in lines.iter_mut().enumerate() {
                    if frame.sides[side].is_some() || frame.sides[side ^ 1].is_none() {
                        continue;
                    }
                    if let Some((bound, cue)) = qualify_opposite(
                        scene,
                        capture,
                        roles,
                        &self.evidence[index],
                        &frame,
                        side,
                        checkpoint,
                    )? {
                        frame.sides[side] = Some(bound);
                        *line = Some(cue);
                    }
                }
                let observed = frame.sides.map(|side| side.is_some());
                let mut region = Region::from_picture(&frame, capture.area, observed)
                    .map_err(|e| e.to_string())?;
                for (side, censored) in physical::camera_censoring(capture, roles, &frame)
                    .into_iter()
                    .enumerate()
                {
                    if censored {
                        region.boundaries[side] = Boundary::CameraClipped;
                    }
                }
                target_geometry = Some(frame);
                Some(region)
            } else {
                None
            };
            Ok(Observation {
                region,
                target_geometry,
                lines,
            })
        })
    }

    fn pose(
        &self,
        scene: &Scene,
        roll_roles: &[Vec<Role>],
        observations: &[Observation],
        placement: physical::objective::Placement,
        size: CommonSize,
        checkpoint: &(impl Fn() -> Result<(), String> + Sync),
    ) -> Result<Solution, String> {
        let started = std::time::Instant::now();
        let fit = |index: usize| {
            checkpoint()?;
            let capture = &self.captures[index];
            let observation = &observations[index];
            let roles = &roll_roles[index];
            let observed = observation.target_geometry.as_ref();
            let found = if let [Some(width), Some(height)] = size.extent {
                physical::objective::fit(
                    scene,
                    capture,
                    roles,
                    physical::objective::Cues {
                        observed,
                        lines: &observation.lines,
                        evidence: &self.evidence[index],
                        placement,
                    },
                    [width, height],
                    checkpoint,
                )?
            } else {
                None
            };
            if let Some(choice) = found {
                let region = Region::from_picture(&choice.frame, capture.area, choice.measured)
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>((Some(region), choice.score))
            } else {
                let score = observation
                    .region
                    .as_ref()
                    .filter(|region| region.visible_crop(capture.area, &[]).is_ok())
                    .and(observed)
                    .map_or(0., |frame| {
                        physical::objective::partial_score(scene, capture, roles, frame)
                    });
                Ok((observation.region.clone(), score))
            }
        };
        let frames = self.workers.map(0..self.captures.len(), fit)?;
        log::debug!(seconds = started.elapsed().as_secs_f64(), photos = frames.len(); "framing pose pass");

        let (pictures, scores): (Vec<_>, Vec<_>) = frames.into_iter().unzip();
        Ok(Solution {
            size,
            pictures,
            objective: scores.into_iter().sum(),
        })
    }
}

/// Propose a roll pose and search bands from independently measured opposing edges.
/// Bands use active-raster fractions; they do not limit where detected lines can compete.
fn roll_placement(
    captures: &[Capture],
    observations: &[Observation],
) -> physical::objective::Placement {
    let mut angles: Vec<_> = observations
        .iter()
        .filter_map(|observation| {
            let region = observation.region.as_ref()?;
            if !region
                .boundaries
                .as_chunks::<2>()
                .0
                .iter()
                .any(|axis| axis.iter().all(Boundary::is_measured))
            {
                return None;
            }
            observation
                .target_geometry
                .as_ref()
                .map(|frame| frame.angle)
        })
        .collect();
    angles.sort_by(f64::total_cmp);
    let angle = angles.get(angles.len() / 2).copied().unwrap_or_default();
    let bands = std::array::from_fn(|side| {
        let axis = side / 2;
        let mut positions = Vec::new();
        for (capture, observation) in captures.iter().zip(observations) {
            let Some(region) = &observation.region else {
                continue;
            };
            let Boundary::Measured {
                plane: [nx, ny, offset],
            } = region.boundaries[side]
            else {
                continue;
            };
            if !region.boundaries[side ^ 1].is_measured() {
                continue;
            }
            let origin = [f64::from(capture.area.x), f64::from(capture.area.y)];
            let size = [
                f64::from(capture.area.width),
                f64::from(capture.area.height),
            ];
            let norm = [nx, ny];
            let cross =
                (offset - norm[axis ^ 1] * (origin[axis ^ 1] + size[axis ^ 1] / 2.)) / norm[axis];
            positions.push((cross - origin[axis]) / size[axis]);
        }
        positions.sort_by(f64::total_cmp);
        let last = positions.len().checked_sub(1)?;
        (last > 0).then(|| {
            let low = positions[last / 4];
            let high = positions[last - last / 4];
            let spread = high - low;
            [low - 2. * spread, high + 2. * spread]
        })
    });
    physical::objective::Placement { bands, angle }
}

fn native_observation(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    baseline: &Areas,
    selected: [Option<Line>; 4],
    checkpoint: &impl Fn() -> Result<(), String>,
) -> Result<(Option<PictureGeometry>, [Option<Line>; 4]), String> {
    let mut best = physical::observe_native(scene, capture, roles, baseline).map(|frame| {
        (
            physical::objective::partial_score(scene, capture, roles, &frame),
            frame,
            selected.clone(),
        )
    });
    // Competing native families use the same edge objective. Finite companion
    // spans are needed to score observed lines, but do not supply dimensions.
    for family in capture.group.families.iter().take(16) {
        checkpoint()?;
        let lines: [Option<Line>; 4] =
            std::array::from_fn(|side| capture.selected_line(family, side).cloned());
        let angles: Vec<_> = lines
            .iter()
            .enumerate()
            .filter_map(|(side, line)| line.as_ref().map(|line| line.physical_angle(side)))
            .collect();
        if angles.is_empty() {
            continue;
        }
        let angle = angles.iter().sum::<f64>() / angles.len() as f64;
        let frame = PictureGeometry {
            size: capture.size,
            angle,
            sides: std::array::from_fn(|side| {
                lines[side]
                    .as_ref()
                    .and_then(|line| native_bound(line, side, capture.size, angle))
            }),
        };
        let areas = Areas {
            picture_observed: frame.sides.map(|side| side.is_some()),
            picture_geometry: Some(frame),
            ..Areas::default()
        };
        if let Some(frame) = physical::observe_native(scene, capture, roles, &areas) {
            let score = physical::objective::partial_score(scene, capture, roles, &frame);
            if best.as_ref().is_none_or(|(best, _, _)| score > *best) {
                best = Some((score, frame, lines));
            }
        }
    }
    Ok(best.map_or((None, selected), |(_, frame, lines)| (Some(frame), lines)))
}

fn qualify_opposite(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    evidence: &Evidence,
    frame: &PictureGeometry,
    side: usize,
    checkpoint: &impl Fn() -> Result<(), String>,
) -> Result<Option<(f64, Line)>, String> {
    let key = crate::scan_regions::lines::SIDES[side];
    let mut passing: Vec<(f64, &Line)> = vec![];
    for line in evidence.lines[key].iter().chain(&evidence.segments[key]) {
        checkpoint()?;
        if line.angle_limit_reached || (line.physical_angle(side) - frame.angle).abs() > 0.75 {
            continue;
        }
        let Some(bound) = native_bound(line, side, capture.size, frame.angle) else {
            continue;
        };
        let mut candidate = frame.clone();
        candidate.sides[side] = Some(bound);
        let observed = candidate.sides.map(|b| b.is_some());
        let areas = Areas {
            picture_observed: observed,
            picture_geometry: Some(candidate),
            ..Areas::default()
        };
        if physical::observe_native(scene, capture, roles, &areas)
            .is_some_and(|actual| actual.sides.map(|b| b.is_some()) == observed)
        {
            passing.push((bound, line));
        }
    }
    let Some(&(bound, line)) = passing.iter().max_by(|a, b| {
        a.1.lower_quartile_gradient_score
            .total_cmp(&b.1.lower_quartile_gradient_score)
    }) else {
        return Ok(None);
    };
    // Nearby cues can mark the same transition; disagreement is not a measured side.
    Ok(passing
        .iter()
        .all(|(other, _)| (bound - other).abs() <= 3.)
        .then(|| (bound, line.clone())))
}

type Measurements = [(SourceId, f64)];

fn axis_hypotheses(values: &Measurements, pitch: f64) -> Vec<&Measurements> {
    let mut result = vec![values];
    if values.len() < 3 {
        return result;
    }
    let centre = |v: &[(SourceId, f64)]| 0.5 * (v[(v.len() - 1) / 2].1 + v[v.len() / 2].1);
    let loss = |v: &[(SourceId, f64)]| {
        let centre = centre(v);
        v.iter()
            .map(|&(_, width)| (width - centre).abs())
            .sum::<f64>()
    };
    // Two one-dimensional medians give a bounded set of search seeds without
    // assuming a percentage at which a measured population becomes a new size.
    let split = (1..values.len())
        .min_by(|&a, &b| {
            let cost = |i| loss(&values[..i]) + loss(&values[i..]);
            cost(a).total_cmp(&cost(b))
        })
        .unwrap();
    for group in [&values[..split], &values[split..]] {
        // Adjacent extent seeds inside one evidence cell lead to the same
        // refinement neighbourhood; keep the more broadly supported seed.
        if group.len() >= 2
            && result
                .iter()
                .all(|v| (centre(v) - centre(group)).abs() >= pitch)
        {
            result.push(group);
        }
    }
    result
}

fn size_hypotheses(sources: &[SourceRegions], pitch: [f64; 2]) -> Vec<CommonSize> {
    let [widths, heights] = CommonSize::measurements(sources);
    if widths.is_empty() || heights.is_empty() {
        return vec![CommonSize::from_measurements(&[&widths[..], &heights[..]])];
    }
    let heights = axis_hypotheses(&heights, pitch[1]);
    axis_hypotheses(&widths, pitch[0])
        .into_iter()
        .flat_map(|width| {
            heights
                .iter()
                .map(move |&height| CommonSize::from_measurements(&[width, height]))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn competing_native_extents_are_not_averaged_into_the_only_trial() {
        let values = [
            (SourceId(1), 60.),
            (SourceId(2), 60.5),
            (SourceId(3), 64.),
            (SourceId(4), 70.),
            (SourceId(5), 71.),
        ];
        let trials = axis_hypotheses(&values, 1.);
        assert_eq!(trials, [&values[..], &values[..3], &values[3..]]);
        let coherent = &values[..2];
        assert_eq!(axis_hypotheses(coherent, 1.), [coherent]);
    }
}
