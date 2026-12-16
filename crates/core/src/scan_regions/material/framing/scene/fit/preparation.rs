use super::*;
use crate::{
    scan_regions::film_support::{Cell, FilmSupport},
    spatial_metadata::{Boundary, Region, RollRegions, SamplingAreas, SourceRegions},
};

pub(super) fn film_limits(capture: &Capture, roles: &[Role]) -> Option<Region> {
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

pub(super) struct Photo {
    pub strips: strips::Strips,
    pub frame: FrameInput,
    pub interior: Option<interior::Interior>,
    pub aperture: aperture::Aperture,
}

fn colour_grid(capture: &Capture) -> Vec<[f32; 3]> {
    let [xs, ys] = grid_axes(capture.size);
    ys.iter()
        .flat_map(|&y| {
            xs.iter()
                .map(move |&x| capture.rgb[(y * capture.size[0] + x) as usize])
        })
        .collect()
}

fn grid_axes([w, h]: [u32; 2]) -> [Vec<u32>; 2] {
    [centres(w, w.min(96)), centres(h, h.min(64))]
}

/// The coarse map accompanies the plain area suggestions. Original-site
/// analysis uses the full geometry classifier and its own safety band.
fn material_grid(size: [u32; 2], roles: &[Role]) -> Material {
    let [xs, ys] = grid_axes(size);
    let labels = ys
        .iter()
        .flat_map(|&y| {
            xs.iter()
                .map(move |&x| match roles[(y * size[0] + x) as usize] {
                    Role::Holder => 'H',
                    Role::BrighterThanBase => 'L',
                    Role::Unknown => 'U',
                    Role::BaseCompatible | Role::AttenuatedCompatible => 'F',
                })
        })
        .collect();
    Material {
        size,
        xs,
        ys,
        labels,
    }
}

impl Photo {
    fn finish(
        self,
        base: Option<&Base>,
        observation: Option<Region>,
        picture: Option<Region>,
    ) -> Result<SourceRegions, String> {
        let Photo {
            frame,
            interior,
            aperture,
            ..
        } = self;
        let FrameInput { input, capture, .. } = frame;
        let holder_opening = aperture
            .frame
            .sides
            .iter()
            .any(Option::is_some)
            .then(|| Region::from_picture(&aperture.frame, capture.area, [false; 4]))
            .transpose()
            .map_err(|e| e.to_string())?;
        let opening = if holder_opening.is_some() {
            aperture.window(&capture, |i| !aperture.outside[i])
        } else {
            // The statistical canvas can extend to the raster. This is
            // neither a physical opening nor evidence of clear film.
            (base.is_some() || interior.is_some()).then(|| {
                crate::coverage::Coverage::rectangle(capture.area)
                    .corners()
                    .map(|p| p.0)
            })
        };
        let window = picture
            .as_ref()
            .and_then(|p| p.visible_crop(capture.area, &[]).ok())
            .and_then(|crop| crop.coverage().ok())
            .map(|coverage| coverage.corners().map(|p| p.0))
            .or_else(|| interior.map(|inside| inside.picture));
        let mut areas = Areas {
            opening,
            opening_shared: aperture.shared && opening.is_some(),
            picture: window,
            ..Areas::default()
        };
        let (film, material, support) = if let Some(base) = base {
            let roles = roles(&capture, &aperture.outside, Some(base));
            // A featureless picture touching the holder may support neither
            // a complete physical frame nor an independent texture window.
            // Only after choosing the base, use its attenuated interior.
            if window.is_none() && holder_opening.is_some() {
                areas.picture =
                    aperture.window(&capture, |i| roles[i] == Role::AttenuatedCompatible);
            }
            let film = film_limits(&capture, &roles);
            let material = material_grid(capture.size, &roles);
            let support = FilmSupport::new(
                capture.size,
                roles.into_iter().map(|role| match role {
                    Role::BaseCompatible => Cell::Clear,
                    Role::AttenuatedCompatible => Cell::Attenuated,
                    Role::BrighterThanBase | Role::Holder | Role::Unknown => Cell::Excluded,
                }),
            );
            (film, Some(material), Some(support))
        } else {
            (None, None, None)
        };
        let mut sampling = SamplingAreas::new(&areas);
        sampling.film_support = support;
        Ok(SourceRegions {
            input,
            picture,
            observation,
            film,
            holder_opening,
            sampling,
            material,
        })
    }
}

pub(in super::super::super) fn run(
    frames: Vec<FrameInput>,
    white_balance: [f64; 4],
    workers: &SpatialWorkers,
    checkpoint: &(impl Fn() -> Result<(), String> + Sync),
) -> Result<RollRegions, String> {
    let grids = workers.map(&frames, |frame| {
        checkpoint()?;
        Ok::<_, String>(colour_grid(&frame.capture))
    })?;
    let bright = fit_base(&grids);
    let candidates = base_peaks(&grids, false);
    drop(grids);
    checkpoint()?;
    let mut photos = workers.map(frames, |frame| {
        checkpoint()?;
        let interior = interior::observe(&frame.capture);
        let aperture = aperture::Aperture::observe(&frame.capture, bright.as_ref());
        Ok::<_, String>(Photo {
            strips: strips::Strips::collect(&frame.capture),
            frame,
            interior,
            aperture,
        })
    })?;
    let dimensions = aperture::Aperture::dimensions(photos.iter().map(|p| &p.aperture));
    for photo in &mut photos {
        checkpoint()?;
        photo.aperture.locate(dimensions);
    }
    let search = search::Search {
        photos: &photos,
        workers,
    };
    let best = search.run(bright.into_iter().chain(candidates), checkpoint)?;
    let results: Vec<_> = photos
        .into_iter()
        .zip(best.native)
        .zip(best.pictures)
        .collect();
    let sources = workers.map(results, |((photo, observation), picture)| {
        checkpoint()?;
        photo.finish(best.base.as_ref(), observation, picture)
    })?;
    Ok(RollRegions {
        white_balance,
        sources,
        common_size: best.size,
    })
}
