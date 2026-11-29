//! Compare roll-wide colour and size hypotheses after posing their frames.
use super::*;
use crate::{
    project::SourceId,
    spatial_metadata::{Boundary, CommonSize, Region, SourceRegions},
};

pub(super) struct Search<'a> {
    pub captures: &'a [Capture],
    pub evidence: &'a [Evidence],
    pub model: &'a RollModel,
    pub baselines: &'a [Areas],
    pub lines: &'a [[Option<Line>; 4]],
    pub workers: &'a SpatialWorkers,
}

struct Observation {
    region: Option<Region>,
    target_geometry: Areas,
    lines: [Option<Line>; 4],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct TrialSupport {
    strip_frames: usize,
    measured_edges: usize,
    partial_edges: usize,
}

impl TrialSupport {
    fn native_only(pictures: &[Option<Region>], captures: &[Capture]) -> Self {
        // A partial alternative can win only if it establishes usable visible
        // coverage. An unresolved physical extent alone cannot displace the baseline.
        let partial_edges = pictures
            .iter()
            .zip(captures)
            .filter_map(|(region, capture)| {
                region
                    .as_ref()
                    .filter(|region| region.visible_crop(capture.area, &[]).is_ok())
            })
            .flat_map(|region| &region.boundaries)
            .filter(|boundary| boundary.is_measured())
            .count();
        Self {
            partial_edges,
            ..Self::default()
        }
    }
}

struct Solution {
    size: CommonSize,
    pictures: Vec<Option<Region>>,
    support: TrialSupport,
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
        let mut ambiguous = false;
        let mut runner_up: Option<TrialSupport> = None;
        let mut trial_count = 0;
        let bases = std::iter::once(scene.base.clone()).chain(candidates.into_iter().map(Some));

        for (index, base) in bases.enumerate() {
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
            let sizes = size_hypotheses(sources);
            let mut calibration = None;

            for size in sizes {
                checkpoint()?;
                let solution = if let [Some(width), Some(height)] = size.extent {
                    let dimensions = [width, height];
                    let calibrated = match &mut calibration {
                        Some(calibrated) => calibrated,
                        slot @ None => slot.insert(physical::rigid::group_model(
                            self.captures,
                            self.model,
                            scene,
                            dimensions,
                            checkpoint,
                        )?),
                    };
                    calibrated.set_source_size(dimensions);
                    self.pose(scene, &roles, &observations, size, calibrated, checkpoint)?
                } else {
                    let pictures: Vec<_> =
                        observations.iter().map(|row| row.region.clone()).collect();
                    let support = TrialSupport::native_only(&pictures, self.captures);
                    Solution {
                        size,
                        pictures,
                        support,
                    }
                };
                trial_count += 1;
                log::debug!(trial = trial_count, base = index, dimensions:? = solution.size.extent, support:? = solution.support; "framing hypothesis");

                // A native-only observation remains useful as a fallback (for example a
                // camera-limited picture), but cannot beat a corroborated completed pose.
                let order = best
                    .as_ref()
                    .map(|b| solution.support.cmp(&b.solution.support));
                if order.is_none() || order == Some(std::cmp::Ordering::Greater) {
                    if let Some(previous) = &best {
                        runner_up = Some(previous.solution.support);
                    }
                    ambiguous = false;
                    best = Some(Explanation {
                        base: base.clone(),
                        trial: trial_count,
                        native: observations.iter().map(|row| row.region.clone()).collect(),
                        solution,
                    });
                } else {
                    runner_up = runner_up.max(Some(solution.support));
                    if solution.support != TrialSupport::default()
                        && order == Some(std::cmp::Ordering::Equal)
                    {
                        ambiguous |=
                            !equivalent(&best.as_ref().unwrap().solution, &solution, self.captures);
                    }
                }
            }
        }
        let best = best.expect("the baseline always supplies a size hypothesis");
        log::debug!(hypotheses = trial_count, trial = best.trial, winner:? = best.solution.support, runner_up:? = runner_up, ambiguous; "framing search result");
        if ambiguous {
            scene.base = None;
            for source in sources.iter_mut() {
                source.observation = None;
            }
            return Ok(CommonSize::fit(sources));
        }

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
        let native = self.workers.map(0..self.captures.len(), |index| {
            checkpoint()?;
            native_observation(
                scene,
                &self.captures[index],
                &roll_roles[index],
                &self.baselines[index],
                self.lines[index].clone(),
                checkpoint,
            )
        })?;

        // Only revisit weak cues on axes with little independent size evidence.
        // Neither the missing side nor its search window comes from the roll size.
        let sparse: [bool; 2] = std::array::from_fn(|axis| {
            native
                .iter()
                .filter(|(frame, _)| {
                    frame.as_ref().is_some_and(|frame| {
                        frame.sides[2 * axis].is_some() && frame.sides[2 * axis + 1].is_some()
                    })
                })
                .take(2)
                .count()
                < 2
        });
        self.workers.map(0..native.len(), |index| {
            checkpoint()?;
            let (native, mut lines) = native[index].clone();
            let capture = &self.captures[index];
            let roles = &roll_roles[index];
            let mut target_geometry = self.baselines[index].clone();
            let region = if let Some(mut frame) = native {
                for (side, line) in lines.iter_mut().enumerate() {
                    if !sparse[side / 2]
                        || frame.sides[side].is_some()
                        || frame.sides[side ^ 1].is_none()
                    {
                        continue;
                    }
                    if let Some((bound, cue)) = retry_opposite(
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
                target_geometry.picture_observed = observed;
                target_geometry.picture_weak = [false; 4];
                target_geometry.picture_geometry = Some(frame);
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
        size: CommonSize,
        calibration: &physical::rigid::Calibration,
        checkpoint: &(impl Fn() -> Result<(), String> + Sync),
    ) -> Result<Solution, String> {
        let started = std::time::Instant::now();
        let fit = |index: usize| {
            checkpoint()?;
            let capture = &self.captures[index];
            let observation = &observations[index];
            let roles = &roll_roles[index];
            let mut support = TrialSupport::default();
            let result = physical::rigid::run_group(
                scene,
                Target {
                    capture,
                    evidence: &self.evidence[index],
                    baseline: &observation.target_geometry,
                    lines: observation.lines.clone(),
                },
                roles,
                calibration,
                checkpoint,
            )?;
            let picture = if let Some(choice) = result.proposal {
                support.measured_edges += choice.measured.into_iter().filter(|&v| v).count();
                support.strip_frames += usize::from(physical::has_base_to_light_strip(
                    capture,
                    roles,
                    &choice.physical,
                    choice.measured,
                ));
                Some(
                    Region::from_picture(&choice.physical, capture.area, choice.measured)
                        .map_err(|e| e.to_string())?,
                )
            } else if !result.ambiguous() {
                observation.region.clone().filter(|region| {
                    region
                        .boundaries
                        .iter()
                        .any(|boundary| matches!(boundary, Boundary::CameraClipped))
                })
            } else {
                None
            };
            Ok::<_, String>((picture, support))
        };
        let frames = self.workers.map(0..self.captures.len(), fit)?;
        log::debug!(seconds = started.elapsed().as_secs_f64(), photos = frames.len(); "framing pose pass");

        let mut support = TrialSupport::default();
        let mut pictures = Vec::with_capacity(frames.len());
        for (picture, evidence) in frames {
            pictures.push(picture);
            support.strip_frames += evidence.strip_frames;
            support.measured_edges += evidence.measured_edges;
        }
        if support.strip_frames < 2 {
            support.strip_frames = 0;
        }
        Ok(Solution {
            size,
            pictures,
            support,
        })
    }
}

fn native_observation(
    scene: &Scene,
    capture: &Capture,
    roles: &[Role],
    baseline: &Areas,
    selected: [Option<Line>; 4],
    checkpoint: &impl Fn() -> Result<(), String>,
) -> Result<(Option<PictureGeometry>, [Option<Line>; 4]), String> {
    if let Some(frame) = physical::observe_native(scene, capture, roles, baseline) {
        return Ok((Some(frame), selected));
    }
    // A pooled position prior can suppress a family when individual frames shift.
    // Requalify existing families; do not derive a size from a guessed side.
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
                    .and_then(|line| physical::rigid::native_bound(line, side, capture.size, angle))
            }),
        };
        let areas = Areas {
            picture_observed: frame.sides.map(|side| side.is_some()),
            picture_geometry: Some(frame),
            ..Areas::default()
        };
        if let Some(frame) = physical::observe_native(scene, capture, roles, &areas) {
            return Ok((Some(frame), lines));
        }
    }
    Ok((None, selected))
}

fn retry_opposite(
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
        let Some(bound) = physical::rigid::native_bound(line, side, capture.size, frame.angle)
        else {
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

fn axis_hypotheses(values: &Measurements) -> Vec<&Measurements> {
    let mut result = vec![values];
    if values.len() < 3 || values.last().unwrap().1 <= 1.02 * values[0].1 {
        return result;
    }
    let median = 0.5 * (values[(values.len() - 1) / 2].1 + values[values.len() / 2].1);
    let mut windows: Vec<_> = (0..values.len() - 1)
        .filter_map(|start| {
            let end = start + values[start..].partition_point(|v| v.1 <= 1.02 * values[start].1);
            (end - start >= 2).then_some((start, end))
        })
        .collect();
    windows.sort_by(|&(a, b), &(c, d)| {
        (d - c).cmp(&(b - a)).then_with(|| {
            (values[a].1 - median)
                .abs()
                .total_cmp(&(values[c].1 - median).abs())
        })
    });
    let mut used = vec![];
    for (start, end) in windows {
        if used.iter().any(|&(a, b)| a < end && start < b) {
            continue;
        }
        used.push((start, end));
        let v = &values[start..end];
        let center = 0.5 * (v[(v.len() - 1) / 2].1 + v[v.len() / 2].1);
        if (center - median).abs() > 0.005 * median {
            result.push(v);
        }
        if result.len() == 3 {
            break;
        }
    }
    result
}

fn size_hypotheses(sources: &[SourceRegions]) -> Vec<CommonSize> {
    let [widths, heights] = CommonSize::measurements(sources);
    if widths.is_empty() || heights.is_empty() {
        return vec![CommonSize::from_measurements(&[&widths[..], &heights[..]])];
    }
    let heights = axis_hypotheses(&heights);
    axis_hypotheses(&widths)
        .into_iter()
        .flat_map(|width| {
            heights
                .iter()
                .map(move |&height| CommonSize::from_measurements(&[width, height]))
        })
        .collect()
}

fn equivalent(a: &Solution, b: &Solution, captures: &[Capture]) -> bool {
    let mut compared = false;
    for ((a, b), capture) in a.pictures.iter().zip(&b.pictures).zip(captures) {
        let usable = |region: &Option<Region>| {
            region
                .as_ref()
                .is_some_and(|region| region.visible_crop(capture.area, &[]).is_ok())
        };
        if usable(a) != usable(b) {
            return false;
        }
        let (Some(a), Some(b)) = (a, b) else {
            continue;
        };
        let [w, h] = capture.size.map(f64::from);
        let pitch = (f64::from(capture.area.width) / w).max(f64::from(capture.area.height) / h);
        let camera = crate::coverage::Coverage::rectangle(capture.area).corners();
        for (a, b) in a.boundaries.iter().zip(&b.boundaries) {
            let (Some(a), Some(b)) = (a.plane(), b.plane()) else {
                continue;
            };
            compared = true;
            // Compare boundary-normal shifts separately, including lines on partial
            // frames. The camera gives a finite comparison span without inventing sides.
            for (from, to) in [(a, b), (b, a)] {
                for corner in camera {
                    let [x, y] = corner.0;
                    let distance = from[0] * x + from[1] * y - from[2];
                    let on_line = [x - from[0] * distance, y - from[1] * distance];
                    let shift = to[0] * on_line[0] + to[1] * on_line[1] - to[2];
                    if shift.abs() > 3. * pitch {
                        return false;
                    }
                }
            }
        }
    }
    compared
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
        let trials = axis_hypotheses(&values);
        assert_eq!(trials, [&values[..], &values[..2], &values[3..]]);
        let coherent = &values[..2];
        assert_eq!(axis_hypotheses(coherent), [coherent]);
    }

    #[test]
    fn a_short_picture_edge_can_corroborate_clear_film_ending_at_light() {
        let bounds = [44., 84., 32., 64.];
        let (mut capture, _, scene) = super::super::tests::fixture([128, 96], bounds, None, true);
        for y in 0..96 {
            for x in 0..128 {
                if !(40..88).contains(&x) || !(28..68).contains(&y) {
                    capture.rgb[y * 128 + x] = [40000.; 3];
                }
            }
        }
        let frame = PictureGeometry {
            size: capture.size,
            angle: 0.,
            sides: bounds.map(Some),
        };
        let roles = scene.roles(&capture);
        assert!(physical::has_base_to_light_strip(
            &capture,
            &roles,
            &frame,
            [true, false, false, false]
        ));
        assert!(!physical::has_base_to_light_strip(
            &capture, &roles, &frame, [false; 4]
        ));
    }

    #[test]
    fn tied_completed_placements_distinguish_rounding_from_a_shift() {
        let (capture, _, _) =
            super::super::tests::fixture([128, 96], [16., 112., 12., 84.], None, true);
        let (size, active) = (capture.size, capture.area);
        let picture = |shift, clipped| {
            let observation = PictureGeometry {
                size,
                angle: 0.,
                sides: [16. + shift, 112. + shift, 12. + shift, 84. + shift].map(Some),
            };
            let mut region = Region::from_picture(&observation, active, [true; 4]).unwrap();
            if clipped {
                region.boundaries[0] = Boundary::CameraClipped;
            }
            Some(region)
        };
        let solution = |shift| Solution {
            size: CommonSize::fit(&[]),
            pictures: vec![picture(0., false), picture(shift, true)],
            support: TrialSupport {
                strip_frames: 0,
                measured_edges: 4,
                partial_edges: 0,
            },
        };
        let (other, _, _) =
            super::super::tests::fixture([128, 96], [16., 112., 12., 84.], None, true);
        let captures = [capture, other];
        assert!(equivalent(&solution(0.), &solution(2.5), &captures));
        assert!(!equivalent(&solution(0.), &solution(4.), &captures));
        let mut missing = solution(0.);
        missing.pictures[1] = None;
        assert!(!equivalent(&solution(0.), &missing, &captures));

        let partial = TrialSupport::native_only(&[picture(0., true)], &captures[..1]);
        let mut unresolved = picture(0., true).unwrap();
        unresolved.boundaries[0] = Boundary::Unknown;
        let unsupported = TrialSupport::native_only(&[Some(unresolved)], &captures[..1]);
        assert_eq!(unsupported, TrialSupport::default());
        assert!(partial > unsupported);
        assert!(partial < solution(0.).support);
    }
}
