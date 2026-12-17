//! Compare roll-wide colour and size hypotheses after posing their frames.
use super::preparation::Photo;
use super::*;
use crate::{
    project::SourceId,
    spatial_metadata::{Boundary, CommonSize, Region},
};

pub(super) struct Search<'a> {
    pub photos: &'a [Photo],
    pub workers: &'a SpatialWorkers,
}

struct Observation {
    roles: Vec<Role>,
    region: Option<Region>,
    target_geometry: Option<PictureGeometry>,
    lines: [Option<Line>; 4],
}

struct Pose {
    region: Option<Region>,
    score: f64,
}

pub(super) struct Explanation {
    pub base: Option<Base>,
    pub size: CommonSize,
    pub native: Vec<Option<Region>>,
    pub pictures: Vec<Option<Region>>,
    objective: f64,
}

impl Search<'_> {
    pub(super) fn run(
        &self,
        candidates: impl Iterator<Item = Base>,
        checkpoint: &(impl Fn() -> Result<(), String> + Sync),
    ) -> Result<Explanation, String> {
        // With no visible rebate we can still sample the picture. A colour
        // must earn positive net evidence before it can restrict material.
        let mut best = Explanation {
            base: None,
            size: CommonSize::fit(&[]),
            native: vec![None; self.photos.len()],
            pictures: vec![None; self.photos.len()],
            objective: 0.,
        };
        let pitch = std::array::from_fn(|axis| {
            median(self.photos.iter().map(|p| p.frame.capture.pitch()[axis]))
        });
        let mut tried = vec![];
        let strip_colours = strips::candidates(self.photos.iter().map(|photo| &photo.strips));
        for base in candidates.chain(strip_colours) {
            checkpoint()?;
            if tried.contains(&base) {
                continue;
            }
            tried.push(base);
            // No candidate can hide a contradiction by excluding that site
            // from its own material classification.
            let penalty = self
                .photos
                .iter()
                .filter_map(|p| p.interior.as_ref())
                .map(|inside| inside.penalty(&base))
                .sum::<f64>();
            let started = std::time::Instant::now();
            let observations = self.observe(&base, checkpoint)?;
            log::debug!(seconds = started.elapsed().as_secs_f64(), base = tried.len(); "framing native pass");
            let measurements =
                CommonSize::from_observations(self.photos.iter().zip(&observations).map(
                    |(photo, observation)| {
                        (
                            photo.frame.input.source,
                            photo.frame.capture.area,
                            observation.region.as_ref(),
                        )
                    },
                ));
            let placement = roll_placement(self.photos, &observations);
            let sizes = size_hypotheses(measurements, pitch);
            let poses = self.pose(&base, &observations, placement, &sizes, checkpoint)?;
            for (index, size) in sizes.into_iter().enumerate() {
                checkpoint()?;
                let support = poses.iter().map(|row| row[index].score).sum::<f64>();
                let objective = support - penalty;
                log::debug!(base = tried.len(), dimensions:? = size.extent, support, penalty, objective; "framing hypothesis");
                if objective > best.objective {
                    best = Explanation {
                        base: Some(base),
                        size,
                        native: observations.iter().map(|row| row.region.clone()).collect(),
                        pictures: poses.iter().map(|row| row[index].region.clone()).collect(),
                        objective,
                    };
                }
            }
        }
        log::debug!(colours = tried.len(), supported = best.base.is_some(), score = best.objective; "framing search result");
        Ok(best)
    }

    fn observe(
        &self,
        base: &Base,
        checkpoint: &(impl Fn() -> Result<(), String> + Sync),
    ) -> Result<Vec<Observation>, String> {
        self.workers.map(0..self.photos.len(), |index| {
            checkpoint()?;
            let photo = &self.photos[index];
            let capture = &photo.frame.capture;
            let material = roles(capture, &photo.aperture.outside, Some(base));
            let roles = &material;
            let (mut native, mut lines) = native_observation(base, capture, roles, checkpoint)?;
            if native.is_none()
                && let Some((frame, cues)) = photo.strips.observe(base, capture, roles)
            {
                native = Some(frame);
                lines = cues;
            }
            let mut target_geometry = None;
            let region = if let Some(mut frame) = native {
                for (side, line) in lines.iter_mut().enumerate() {
                    if frame.sides[side].is_some() || frame.sides[side ^ 1].is_none() {
                        continue;
                    }
                    if let Some((bound, cue)) = qualify_opposite(
                        base,
                        capture,
                        roles,
                        &photo.frame.evidence,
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
                roles: material,
                region,
                target_geometry,
                lines,
            })
        })
    }

    fn pose(
        &self,
        base: &Base,
        observations: &[Observation],
        placement: physical::objective::Placement,
        sizes: &[CommonSize],
        checkpoint: &(impl Fn() -> Result<(), String> + Sync),
    ) -> Result<Vec<Vec<Pose>>, String> {
        let started = std::time::Instant::now();
        let fit = |index: usize| {
            checkpoint()?;
            let photo = &self.photos[index];
            let capture = &photo.frame.capture;
            let observation = &observations[index];
            let roles = &observation.roles;
            let observed = observation.target_geometry.as_ref();
            // Finish all size trials here so only active workers retain edge scores.
            let mut edges = physical::objective::Edges::new(base, capture, roles);
            let mut poses = Vec::with_capacity(sizes.len());
            for size in sizes {
                checkpoint()?;
                let found = if let [Some(width), Some(height)] = size.extent {
                    physical::objective::fit(
                        &mut edges,
                        physical::objective::Cues {
                            observed,
                            lines: &observation.lines,
                            evidence: &photo.frame.evidence,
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
                    poses.push(Pose {
                        region: Some(region),
                        score: choice.score,
                    });
                } else {
                    let score = observation
                        .region
                        .as_ref()
                        .filter(|region| {
                            // A measured span can support a colour without locating
                            // a crop. A cut into bare light needs another reference.
                            let span = region
                                .boundaries
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .any(|pair| pair.iter().all(Boundary::is_measured));
                            photo.interior.is_some()
                                || photo.aperture.shared
                                || region.visible_crop(capture.area, &[]).is_ok()
                                || (span && preparation::film_limits(capture, roles).is_none())
                        })
                        .and(observed)
                        .map_or(0., |frame| {
                            physical::objective::partial_score(base, capture, roles, frame)
                        });
                    poses.push(Pose {
                        region: observation.region.clone(),
                        score,
                    });
                }
            }
            Ok::<_, String>(poses)
        };
        let frames = self.workers.map(0..self.photos.len(), fit)?;
        log::debug!(seconds = started.elapsed().as_secs_f64(), photos = frames.len(); "framing pose pass");

        Ok(frames)
    }
}

/// Propose a roll pose and search bands from independently measured opposing edges.
/// Bands use source pixels relative to the scan centre; they guide, not constrain, local poses.
fn roll_placement(
    photos: &[Photo],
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
        for (photo, observation) in photos.iter().zip(observations) {
            let capture = &photo.frame.capture;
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
            positions.push(cross - origin[axis] - size[axis] * 0.5);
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
    base: &Base,
    capture: &Capture,
    roles: &[Role],
    checkpoint: &impl Fn() -> Result<(), String>,
) -> Result<(Option<PictureGeometry>, [Option<Line>; 4]), String> {
    let mut best = None;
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
        if let Some(frame) = physical::observe_native(base, capture, roles, frame) {
            let score = physical::objective::partial_score(base, capture, roles, &frame);
            if best.as_ref().is_none_or(|(best, _, _)| score > *best) {
                best = Some((score, frame, lines));
            }
        }
    }
    Ok(
        best.map_or((None, [const { None }; 4]), |(_, frame, lines)| {
            (Some(frame), lines)
        }),
    )
}

fn qualify_opposite(
    base: &Base,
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
        if physical::observe_native(base, capture, roles, candidate)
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

fn size_hypotheses(
    [widths, heights]: [Vec<(SourceId, f64)>; 2],
    pitch: [f64; 2],
) -> Vec<CommonSize> {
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
