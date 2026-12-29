//! Bound a mapped output rectangle, including interior extrema and all colour planes.
use super::{CellRegion, Error, Lens, Map};

impl Lens {
    pub(in super::super) fn input(&self, output: CellRegion) -> Result<CellRegion, Error> {
        if matches!(self.map, Map::Sampled { scales: 0, .. }) {
            return Ok(output);
        }

        // Each piece has a smaller radius range than the whole unit. Subdivision
        // tightens the enclosure without relying on any particular extremum being
        // at a sampled point. All positions are pixel indices, not cell edges.
        let center = self.center.map(f64::from);
        let radius = f64::from(self.radius);
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        let piece = |axis: usize, i: u32| {
            let origin = f64::from([output.x, output.y][axis]) - center[axis];
            let step = f64::from([output.width, output.height][axis] - 1) / 4.;
            [
                origin + step * f64::from(i),
                origin + step * f64::from(i + 1),
            ]
        };
        for y in 0..4 {
            for x in 0..4 {
                let offsets = [piece(0, x), piece(1, y)];
                let nearest = offsets.map(|[a, b]| 0_f64.clamp(a, b));
                let farthest = offsets.map(|[a, b]| a.abs().max(b.abs()));
                let r = |[dx, dy]: [f64; 2]| (dx.hypot(dy) / radius).min(1.);
                let (scales, shift) = self.envelope(r(nearest), r(farthest));
                for axis in 0..2 {
                    for d in offsets[axis] {
                        for scale in scales {
                            let p = center[axis] + d * scale;
                            low[axis] = low[axis].min(p - shift);
                            high[axis] = high[axis].max(p + shift);
                        }
                    }
                }
            }
        }

        // Two sites for cubic support plus a guard for f32 position arithmetic.
        // Clamping each end retains the true boundary even for fully outside maps.
        let axis = |i: usize, first: i32, last: i32| {
            let start = (low[i].floor() - 3.).clamp(f64::from(first), f64::from(last - 1)) as i32;
            let end = (high[i].ceil() + 4.).clamp(f64::from(first + 1), f64::from(last)) as i32;
            (start, (end - start) as u32)
        };
        let (x, width) = axis(0, self.support.x, self.support.right());
        let (y, height) = axis(1, self.support.y, self.support.bottom());
        CellRegion::new([x, y], [width, height]).validate()
    }

    // Bound the radial multiplier and the absolute non-radial shift (in pixels).
    fn envelope(&self, near: f64, far: f64) -> ([f64; 2], f64) {
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        let shift = match &self.map {
            Map::Sampled { knots, scales, .. } => {
                // A linear interpolant stays between its endpoint values. Include
                // both knots even if shader rounding crosses a knot boundary.
                let last = scales - 1;
                let index = |r: f64| (r * last as f64 - 0.5).clamp(0., last as f64);
                let first = index(near - 1e-6).floor() as usize;
                let end = index(far + 1e-6).ceil() as usize;
                for row in &knots[first..=end] {
                    for &offset in &row[..3] {
                        low = low.min(1. + f64::from(offset));
                        high = high.max(1. + f64::from(offset));
                    }
                }
                0.
            }
            #[cfg(feature = "dng-sdk")]
            Map::Rectilinear { radial, tangential } => {
                let mut shift = 0_f64;
                for (terms, [p, q]) in radial.iter().zip(tangential) {
                    let [a, b, c, d] = terms.map(f64::from);
                    let mut min = 1. + a;
                    let mut max = min;
                    for (power, k) in [(2, b), (4, c), (6, d)] {
                        let ends = [k * near.powi(power), k * far.powi(power)];
                        min += ends[0].min(ends[1]);
                        max += ends[0].max(ends[1]);
                    }
                    low = low.min(min);
                    high = high.max(max);
                    // |2xy| <= r² and r² + 2x² <= 3r².
                    let t = f64::from(p.abs()) + f64::from(q.abs());
                    let roundoff = 32.
                        * f64::from(f32::EPSILON)
                        * (1. + a.abs() + b.abs() + c.abs() + d.abs() + 3. * t);
                    shift = shift.max(f64::from(self.radius) * (3. * far * far * t + roundoff));
                }
                shift
            }
        };
        ([low, high], shift)
    }
}
