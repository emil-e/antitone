//! Project the visible review outlines once, so picking follows exactly what is painted.
use super::*;
use crate::editor::canvas::outline::{distance_to_segment, screen_source_point};
use crate::viewport::CanvasLayout;
use antitone_dust_detection::search::Outline;
use egui::{Color32, Painter, Pos2, Stroke};

enum Footprint {
    Circle(f32),
    Contours(Vec<Vec<Pos2>>),
}

pub(super) struct Location {
    pub index: usize,
    center: Pos2,
    shape: Footprint,
}

pub(super) fn project(
    candidates: &[Candidate],
    sensitivity: f64,
    layout: CanvasLayout,
) -> Vec<Location> {
    visible_indices(candidates, sensitivity)
        .filter(|&i| candidates[i].checked)
        .map(|index| {
            let item = &candidates[index].suggestion;
            let center = screen_source_point(layout, item.point.map(|v| f64::from(v) + 0.5));
            let shape = match &item.outline {
                Outline::Circle { source_radius } => {
                    Footprint::Circle(source_radius * layout.scale)
                }
                Outline::Contours(paths) => Footprint::Contours(
                    paths
                        .iter()
                        .map(|path| {
                            path.iter()
                                .map(|&p| screen_source_point(layout, p))
                                .collect()
                        })
                        .collect(),
                ),
            };
            Location {
                index,
                center,
                shape,
            }
        })
        .collect()
}

// Prefer the nearest seed inside overlapping outlines. Equal distances keep list order.
pub(super) fn pick(locations: &[Location], at: Pos2) -> Option<usize> {
    locations
        .iter()
        .filter(|loc| match &loc.shape {
            Footprint::Circle(radius) => loc.center.distance(at) <= *radius + 0.5,
            Footprint::Contours(paths) => paths.iter().any(|path| contains(path, at)),
        })
        .min_by(|a, b| {
            a.center
                .distance_sq(at)
                .total_cmp(&b.center.distance_sq(at))
        })
        .map(|loc| loc.index)
}

fn contains(path: &[Pos2], at: Pos2) -> bool {
    let Some(mut start) = path.last().copied() else {
        return false;
    };
    let mut inside = false;
    for &end in path {
        if distance_to_segment(at, start, end) <= 0.5 {
            return true;
        }
        if (start.y > at.y) != (end.y > at.y)
            && at.x < start.x + (end.x - start.x) * (at.y - start.y) / (end.y - start.y)
        {
            inside = !inside;
        }
        start = end;
    }
    inside
}

impl Location {
    pub fn paint(self, painter: &Painter, color: Color32, width: f32) {
        let outer = Stroke::new(width + 2., Color32::BLACK);
        let inner = Stroke::new(width, color);
        match self.shape {
            Footprint::Circle(r) => {
                painter.circle_stroke(self.center, r, outer);
                painter.circle_stroke(self.center, r, inner);
            }
            Footprint::Contours(paths) => {
                for path in paths {
                    painter.add(egui::Shape::closed_line(path.clone(), outer));
                    painter.add(egui::Shape::closed_line(path, inner));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn picking_respects_concavities_and_resolves_overlap_by_seed_distance() {
        let outline = Location {
            index: 4,
            center: pos2(3., 3.),
            shape: Footprint::Contours(vec![vec![
                pos2(0., 0.),
                pos2(30., 0.),
                pos2(30., 5.),
                pos2(5., 5.),
                pos2(5., 30.),
                pos2(0., 30.),
            ]]),
        };
        let circle = Location {
            index: 7,
            center: pos2(10., 3.),
            shape: Footprint::Circle(10.),
        };
        let locations = [outline, circle];
        assert_eq!(pick(&locations, pos2(3., 3.)), Some(4));
        assert_eq!(pick(&locations, pos2(10., 3.)), Some(7));
        assert_eq!(pick(&locations, pos2(30., 5.)), Some(4));
        assert_eq!(pick(&locations, pos2(24., 24.)), None);
    }
}
