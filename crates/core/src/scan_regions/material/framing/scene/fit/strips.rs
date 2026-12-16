//! A narrow strip can be lost entirely between the roll colour grid's rows.
//! Sample beside actual lines; this nominates a colour, never numerical Dmin.
use super::*;

const SPREAD: f64 = 0.06;

fn plateau(capture: &Capture, side: usize, line: &Line) -> Option<[f64; 3]> {
    let size = capture.size;
    let extent = f64::from(size[side / 2]);
    let distance = if side.is_multiple_of(2) {
        line.midpoint_pixel + 0.5
    } else {
        extent - line.midpoint_pixel - 0.5
    };
    if distance > extent / 12. || line.partial_span {
        return None;
    }
    let samples: Vec<_> = (0..64)
        .filter_map(|i| {
            let along = (i as f64 + 0.5) / 64. * f64::from(size[1 - side / 2]);
            let offset = if side.is_multiple_of(2) { -3. } else { 3. };
            let sample = |d| {
                let cross = line.cross(side, size, along) + d;
                let p = if side < 2 {
                    [cross, along]
                } else {
                    [along, cross]
                };
                logs(capture.rgb(p.map(|x| x.floor() as i32))?)
            };
            let outer = sample(offset)?;
            let inner = sample(-offset)?;
            (0..3).all(|ch| outer[ch] > inner[ch]).then_some(outer)
        })
        .collect();
    if samples.len() < 48 {
        return None;
    }
    let mean = std::array::from_fn(|ch| median(samples.iter().map(|v| v[ch])));
    // Camera sensitivities can put green above red. A roll colour can
    // corroborate such a strip, but it cannot bootstrap a colour by itself.
    ((mean[1] - mean[2] > 3. * SPREAD)
        && samples.iter().filter(|v| matches_base(**v, mean)).count() >= 48)
        .then_some(mean)
}

fn matches_base(v: [f64; 3], mean: [f64; 3]) -> bool {
    (0..3).all(|ch| (v[ch] - mean[ch]).abs() <= 3. * SPREAD)
}

struct Cue {
    line: usize,
    colour: [f64; 3],
}

pub(super) struct Strips {
    sides: [Vec<Cue>; 4],
}

impl Strips {
    pub(super) fn collect(capture: &Capture) -> Self {
        let sides = std::array::from_fn(|side| {
            capture.group.lines[side]
                .iter()
                .enumerate()
                .filter_map(|(line, l)| {
                    Some(Cue {
                        line,
                        colour: plateau(capture, side, l)?,
                    })
                })
                .collect()
        });
        Self { sides }
    }

    pub(super) fn observe(
        &self,
        base: &Base,
        capture: &Capture,
        roles: &[Role],
    ) -> Option<(PictureGeometry, [Option<Line>; 4])> {
        // Match against the colour being evaluated, including candidates
        // supplied by the grid rather than by a warm strip.
        let lines: [Option<Line>; 4] = std::array::from_fn(|side| {
            let cue = self.sides[side]
                .iter()
                .find(|cue| matches_base(cue.colour, base.mean))?;
            Some(capture.group.lines[side][cue.line].clone())
        });
        let angles: Vec<_> = lines
            .iter()
            .enumerate()
            .filter_map(|(side, line)| Some(line.as_ref()?.physical_angle(side)))
            .collect();
        if angles.is_empty() {
            return None;
        }
        let angle = median(angles.iter().copied());
        if angles.iter().any(|a| (a - angle).abs() > 0.75) {
            return None;
        }
        let frame = PictureGeometry {
            size: capture.size,
            angle,
            sides: std::array::from_fn(|side| {
                native_bound(lines[side].as_ref()?, side, capture.size, angle)
            }),
        };
        let measured = physical::measured_sides(base, capture, roles, frame)?;
        (measured.sides.iter().flatten().count() == angles.len()).then_some((measured, lines))
    }
}

// A cut into bare light and a film rebate can both be stable plateaus.
// Keep separate colour populations rather than averaging across materials.
pub(super) fn candidates<'a>(strips: impl Iterator<Item = &'a Strips>) -> Vec<Base> {
    let mut groups: Vec<Vec<[f64; 3]>> = Vec::new();
    for cue in strips.flat_map(|photo| photo.sides.iter().flatten()) {
        let colour = cue.colour;
        if colour[0] - colour[1] <= 3. * SPREAD {
            continue;
        }
        if let Some(group) = groups.iter_mut().find(|g| matches_base(g[0], colour)) {
            group.push(colour);
        } else {
            groups.push(vec![colour]);
        }
    }
    // Bound the extra roll-wide trials as for the grid peaks.
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    groups
        .into_iter()
        .take(4)
        .map(|g| Base {
            mean: std::array::from_fn(|ch| median(g.iter().map(|v| v[ch]))),
            spread: [SPREAD; 3],
        })
        .collect()
}
