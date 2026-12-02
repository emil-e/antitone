use super::*;
use crate::{
    project::Development,
    scan_regions::film_support::{Cell, FilmSupport},
    spatial_metadata::{Boundary, Group, Input, Region, SamplingAreas, SourceRegions},
};

fn film_limits(capture: &Capture, roles: &[Role]) -> Option<Region> {
    let mut region = None;
    for side in 0..4 {
        let mut candidates: Vec<_> = capture.group.lines[side].iter().collect();
        candidates.sort_by(|a, b| {
            (b.gradient_ratio * b.fraction()).total_cmp(&(a.gradient_ratio * a.fraction()))
        });
        for line in candidates {
            let angle = line.physical_angle(side);
            let Some(bound) = native_bound(line, side, capture.size, angle) else {
                continue;
            };
            let camera = [
                [0., 0.],
                [f64::from(capture.size[0]), 0.],
                capture.size.map(f64::from),
                [0., f64::from(capture.size[1])],
            ]
            .map(|p| project(p, angle));
            let mut frame = PictureGeometry {
                size: capture.size,
                angle,
                sides: std::array::from_fn(|s| {
                    let values = camera.iter().map(|p| p[usize::from(s >= 2)]);
                    Some(if s.is_multiple_of(2) {
                        values.fold(f64::INFINITY, f64::min)
                    } else {
                        values.fold(f64::NEG_INFINITY, f64::max)
                    })
                }),
            };
            frame.sides[side] = Some(bound);
            if measure(capture, roles, &frame, side, line).kind() != Kind::FilmLimit {
                continue;
            }
            frame.sides = std::array::from_fn(|s| (s == side).then_some(bound));
            let Ok(measured) = Region::from_picture(&frame, capture.area, [true; 4]) else {
                continue;
            };
            let output = region.get_or_insert_with(|| Region {
                angle: measured.angle,
                skew: measured.skew,
                boundaries: std::array::from_fn(|_| Boundary::Unknown),
            });
            output.boundaries[side] = measured.boundaries[side].clone();
            break;
        }
    }
    region.filter(|region| region.validate().is_ok())
}

pub(in super::super::super) fn run(
    captures: &[Capture],
    evidence: &[Evidence],
    inputs: Vec<Input>,
    development: Development,
    workers: &SpatialWorkers,
    checkpoint: &(impl Fn() -> Result<(), String> + Sync),
) -> Result<Group, String> {
    checkpoint()?;
    let model = RollModel::fit(captures).map_err(|e| e.to_string())?;
    let references: Vec<_> = captures.iter().collect();
    let (mut scene, candidates) = Scene::fit_with_candidates(&references, &model, true);
    let mut baselines = vec![];
    let mut lines = vec![];
    for (index, capture) in captures.iter().enumerate() {
        checkpoint()?;
        baselines.push(
            model
                .areas(index, capture, capture.size, &capture.rgb)
                .map_err(|e| e.to_string())?,
        );
        lines.push(selected_lines(&model, index, capture));
    }
    let mut sampling = baselines.clone();

    let mut sources = Vec::with_capacity(captures.len());
    let holder = PictureGeometry {
        size: scene.size,
        angle: 0.,
        sides: holder_limits(&scene, 0.),
    };
    for ((capture, input), sampling) in captures.iter().zip(inputs).zip(&sampling) {
        checkpoint()?;
        let holder_opening = holder
            .sides
            .iter()
            .any(Option::is_some)
            .then(|| Region::from_picture(&holder, capture.area, [false; 4]))
            .transpose()
            .map_err(|e| e.to_string())?;
        sources.push(SourceRegions {
            input,
            picture: None,
            observation: None,
            film: None,
            holder_opening,
            sampling: SamplingAreas::new(sampling),
            material: sampling.material.clone(),
        });
    }
    let search = search::Search {
        captures,
        evidence,
        baselines: &baselines,
        lines: &lines,
        workers,
    };
    let common_size = search.run(&mut scene, candidates, &mut sources, checkpoint)?;
    let mut masks = Vec::with_capacity(captures.len());
    for (index, ((capture, source), areas)) in captures
        .iter()
        .zip(&mut sources)
        .zip(&mut sampling)
        .enumerate()
    {
        checkpoint()?;
        let roles = scene.roles(capture);
        source.film = film_limits(capture, &roles);
        masks.push(scene.base.as_ref().map(|_| {
            FilmSupport::new(
                capture.size,
                roles.into_iter().map(|role| match role {
                    Role::BaseCompatible => Cell::Clear,
                    Role::AttenuatedCompatible => Cell::Attenuated,
                    Role::BrighterThanBase | Role::Holder | Role::Unknown => Cell::Excluded,
                }),
            )
        }));
        // Holder evidence is fixed across film-base hypotheses. Use the framing-supported
        // base for sampling exclusions as well: an older material prior can accept bare
        // light as film, or deny the shared opening to a photo with no bare light.
        let Some(selection) = scene
            .base
            .as_ref()
            .and_then(|base| model.sampling_selection(index, base))
        else {
            continue;
        };
        if areas.opening.is_some() {
            areas.material = Some(selection.material);
        } else if source.picture.is_some()
            && let Some(recovery) = model
                .recover_shared_opening(capture, selection)
                .map_err(|e| e.to_string())?
        {
            *areas = recovery;
        }
    }
    model
        .refine_areas(&mut sampling)
        .map_err(|e| e.to_string())?;
    for ((source, areas), mask) in sources.iter_mut().zip(&sampling).zip(masks) {
        source.sampling = SamplingAreas::new(areas);
        source.sampling.film_support = mask;
        source.material = areas.material.clone();
    }
    Ok(Group {
        development,
        sources,
        common_size,
    })
}
