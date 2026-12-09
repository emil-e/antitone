//! Rectangular reads of contributing source cells, including real-edge extension.
use super::*;

impl Reconstruction {
    // Execution may acquire unused cells inside an admitted partition: overlap weights,
    // not the read rectangle, determine their contribution. Keep precise support separate
    // for content identity so unused pixels do not invalidate a reconstructed result.
    pub(super) fn source_window(&self, part: Rect, output: Rect) -> Option<Rect> {
        self.source_parts(part, output).into_iter().reduce(|a, b| {
            let x = a.x.min(b.x);
            let y = a.y.min(b.y);
            Rect::new(
                [x, y],
                [
                    (a.right().max(b.right()) - x) as u32,
                    (a.bottom().max(b.bottom()) - y) as u32,
                ],
            )
        })
    }

    /// Cover demand with disjoint slices anchored to the input lattice, not the viewport.
    pub(super) fn input_slices(&self, demand: Rect, size: [u32; 2]) -> Result<WorkUnits, Error> {
        tiled_units(self.covering_slices(demand, size)?, size).map_err(Into::into)
    }

    pub(super) fn covering_slices(&self, demand: Rect, size: [u32; 2]) -> Result<Rect, Error> {
        let origin = self
            .input
            .bounds
            .map_or([0, 0], |bounds| [bounds.x, bounds.y]);
        let low = [demand.x, demand.y];
        let high = [demand.right(), demand.bottom()];
        let first: [i32; 2] = std::array::from_fn(|axis| {
            let step = i64::from(size[axis]);
            let origin = i64::from(origin[axis]);
            (origin + (i64::from(low[axis]) - origin).div_euclid(step) * step)
                .max(i64::from(i32::MIN)) as i32
        });
        let last: [i32; 2] = std::array::from_fn(|axis| {
            let step = i64::from(size[axis]);
            let origin = i64::from(origin[axis]);
            let end = origin + (i64::from(high[axis]) - origin + step - 1).div_euclid(step) * step;
            let limit = self
                .input
                .bounds
                .map_or(i32::MAX, |bounds| [bounds.right(), bounds.bottom()][axis]);
            end.min(i64::from(limit)) as i32
        });
        Rect::new(
            first,
            std::array::from_fn(|axis| (i64::from(last[axis]) - i64::from(first[axis])) as u32),
        )
        .validate()
        .map_err(Into::into)
    }

    pub(super) fn source_parts(&self, part: Rect, output: Rect) -> Vec<Rect> {
        let corners = [
            [output.x, output.y],
            [output.right(), output.y],
            [output.right(), output.bottom()],
            [output.x, output.bottom()],
        ]
        .map(|point| point.map(f64::from));
        let polygons = [self.mapping, self.packed].map(|map| corners.map(|point| map.point(point)));
        let roundoff = if self.mapping.integral() {
            [0.; 2]
        } else {
            self.mapping.roundoff(output)
        };
        let complete = self
            .support
            .map(|support| support.coverage.corners().map(|point| point.0));
        let mut result: Vec<Rect> = Vec::new();
        for y in part.y..part.bottom() {
            let mut low = f64::INFINITY;
            let mut high = f64::NEG_INFINITY;
            for polygon in polygons {
                let mut first = f64::from(y) - roundoff[1];
                let mut end = f64::from(y) + 1. + roundoff[1];
                if self.support.is_none()
                    && let Some(bounds) = self.input.bounds
                {
                    if y == bounds.y {
                        first =
                            first.min(polygon.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min));
                    }
                    if y + 1 == bounds.bottom() {
                        end = end.max(
                            polygon
                                .iter()
                                .map(|p| p[1])
                                .fold(f64::NEG_INFINITY, f64::max),
                        );
                    }
                }
                if let Some(span) = row_span(polygon, first, end) {
                    low = low.min(span[0] - roundoff[0]);
                    high = high.max(span[1] + roundoff[0]);
                }
            }
            if !low.is_finite() || !high.is_finite() {
                continue;
            }
            if self.support.is_none()
                && let Some(bounds) = self.input.bounds
            {
                low = low.clamp(f64::from(bounds.x), f64::from(bounds.right() - 1));
                high = high.clamp(f64::from(bounds.x + 1), f64::from(bounds.right()));
            }
            if let Some(polygon) = complete {
                let Some(span) = row_span(polygon, f64::from(y), f64::from(y) + 1.) else {
                    continue;
                };
                // Complete reconstruction's existing mask admits exact source-cell coverage.
                low = low.max(span[0].floor());
                high = high.min(span[1].ceil());
            }
            let first = low.floor().max(f64::from(part.x)) as i32;
            let end = high.ceil().min(f64::from(part.right())) as i32;
            if end <= first {
                continue;
            }
            if let Some(previous) = result.last_mut()
                && previous.x == first
                && previous.right() == end
                && previous.bottom() == y
            {
                previous.height += 1;
            } else {
                result.push(Rect::new([first, y], [(end - first) as u32, 1]));
            }
        }
        result
    }
}

fn row_span(polygon: [[f64; 2]; 4], low: f64, high: f64) -> Option<[f64; 2]> {
    let [a, b, c, d] = polygon;
    if (a[1] == b[1] && b[0] == c[0] && c[1] == d[1] && d[0] == a[0])
        || (a[0] == b[0] && b[1] == c[1] && c[0] == d[0] && d[1] == a[1])
    {
        return (low.max(a[1].min(c[1])) < high.min(a[1].max(c[1])))
            .then_some([a[0].min(c[0]), a[0].max(c[0])]);
    }
    // Clipping four edges to a horizontal strip produces at most eight vertices.
    let mut vertices = [[0.; 2]; 8];
    vertices[..4].copy_from_slice(&polygon);
    let mut count = 4;
    for (edge, greater) in [(low, true), (high, false)] {
        if count == 0 {
            return None;
        }
        let mut clipped = [[0.; 2]; 8];
        let mut clipped_count = 0;
        let inside = |point: [f64; 2]| {
            if greater {
                point[1] >= edge
            } else {
                point[1] <= edge
            }
        };
        let mut a = vertices[count - 1];
        for &b in &vertices[..count] {
            if inside(a) != inside(b) {
                let fraction = (edge - a[1]) / (b[1] - a[1]);
                clipped[clipped_count] = [a[0] + fraction * (b[0] - a[0]), edge];
                clipped_count += 1;
            }
            if inside(b) {
                clipped[clipped_count] = b;
                clipped_count += 1;
            }
            a = b;
        }
        vertices = clipped;
        count = clipped_count;
    }
    let vertices = &vertices[..count];
    let min_y = vertices
        .iter()
        .map(|point| point[1])
        .fold(f64::INFINITY, f64::min);
    let max_y = vertices
        .iter()
        .map(|point| point[1])
        .fold(f64::NEG_INFINITY, f64::max);
    if max_y <= min_y {
        return None;
    }
    Some([
        vertices
            .iter()
            .map(|point| point[0])
            .fold(f64::INFINITY, f64::min),
        vertices
            .iter()
            .map(|point| point[0])
            .fold(f64::NEG_INFINITY, f64::max),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_aligned_row_support_includes_area_but_not_boundary_contact() {
        let rectangle = [[12., 7.], [20., 7.], [20., 11.], [12., 11.]];
        for start in 0..4 {
            let corners: [[f64; 2]; 4] = std::array::from_fn(|i| rectangle[(start + i) % 4]);
            for polygon in [corners, [corners[3], corners[2], corners[1], corners[0]]] {
                assert_eq!(row_span(polygon, 8., 9.), Some([12., 20.]));
                assert_eq!(row_span(polygon, 6., 8.), Some([12., 20.]));
                assert_eq!(row_span(polygon, 6., 7.), None);
                assert_eq!(row_span(polygon, 11., 12.), None);
                assert_eq!(row_span(polygon, 9., 9.), None);
            }
        }
    }

    #[test]
    fn oblique_row_support_uses_edge_intersections_and_interior_vertices() {
        // Side edges are x=y/2 and x=3.5+y/2 between y=1 and y=4.
        let skewed = [[0., 0.], [4., 1.], [6., 5.], [2., 4.]];
        assert_eq!(row_span(skewed, 1., 2.), Some([0.5, 4.5]));
        assert_eq!(row_span(skewed, 2., 3.), Some([1., 5.]));

        // Both horizontal clips intersect two edges; the result has six vertices.
        let diamond = [[0., 2.], [3., 0.], [6., 2.], [3., 4.]];
        assert_eq!(row_span(diamond, 1., 3.), Some([0., 6.]));
        assert_eq!(row_span(diamond, 0., 1.), Some([1.5, 4.5]));
        assert_eq!(row_span(diamond, 4., 5.), None);
    }

    #[test]
    fn nearly_axis_aligned_support_still_clips_its_oblique_edges() {
        let epsilon = 1. / 65536.;
        let polygon = [
            [12., 7.],
            [20., 7. + epsilon],
            [20. - epsilon, 11. + epsilon],
            [12. - epsilon, 11.],
        ];
        let span = row_span(polygon, 8., 9.).unwrap();
        assert!(span[0] < 12.);
        assert!(span[1] < 20.);
    }

    fn reconstruction(bounds: Option<Rect>) -> Reconstruction {
        let mapping = Mapping {
            start: [0.; 2],
            axes: [[1., 0.], [0., 1.]],
        };
        Reconstruction {
            tiled: true,
            input: Domain {
                bounds,
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            mapping,
            packed: mapping,
            coverage: 8,
            support: None,
        }
    }

    #[test]
    fn covering_slices_keep_the_same_input_lattice_across_moving_demands() {
        let reconstruction = reconstruction(Some([17, 23, 512, 384].into()));
        let first: Rect = [180, 125, 34, 18].into();
        let moved: Rect = [181, 126, 34, 18].into();
        let expected: Rect = [145, 119, 128, 32].into();
        assert_eq!(
            reconstruction.covering_slices(first, [128, 32]).unwrap(),
            expected
        );
        assert_eq!(
            reconstruction.covering_slices(moved, [128, 32]).unwrap(),
            expected
        );
        let crossing: Rect = [270, 125, 34, 18].into();
        let slices = reconstruction
            .input_slices(crossing, [128, 32])
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(slices, [expected, [273, 119, 128, 32].into()]);
        assert!(
            slices
                .iter()
                .all(|slice| slice.width * slice.height == 128 * 32)
        );
    }

    #[test]
    fn slices_clip_only_at_true_input_edges_and_support_negative_unbounded_cells() {
        let bounds: Rect = [17, 23, 301, 157].into();
        let reconstruction = reconstruction(Some(bounds));
        let demand: Rect = [310, 170, 8, 10].into();
        let covered = reconstruction.covering_slices(demand, [128, 32]).unwrap();
        assert_eq!(covered, [273, 151, 45, 29].into());
        assert!(bounds.contains_region(covered));
        assert!(covered.contains_region(demand));
        let unbounded = self::reconstruction(None);
        assert_eq!(
            unbounded
                .covering_slices([-7, -3, 10, 8].into(), [8, 4])
                .unwrap(),
            [-8, -4, 16, 12].into()
        );
        let edge = unbounded
            .covering_slices([i32::MAX - 3, i32::MAX - 2, 3, 2].into(), [8, 4])
            .unwrap();
        assert_eq!(edge.right(), i32::MAX);
        assert_eq!(edge.bottom(), i32::MAX);
    }
}
