//! An opening can move between scans. Share its measured spans, not its pose
//! or a vote at matching raster coordinates.
use super::*;
use crate::scan_regions::opening;

pub(super) struct Aperture {
    pub outside: Vec<bool>,
    pub frame: PictureGeometry,
    pub shared: bool,
    scales: [f64; 2],
}

impl Aperture {
    pub fn observe(capture: &Capture, bright: Option<&Base>) -> Self {
        // Four stops below the bright roll population in every channel
        // nominates exterior runs. Darkness by itself is not a holder.
        let size = capture.size;
        let outside = bright.map_or_else(
            || vec![false; capture.rgb.len()],
            |base| opening::exterior(capture, base.mean.map(|v| v.exp2() / 16.)),
        );
        let angle = opening::pose(size, &outside);
        let sides = rails(size, &outside, angle);
        Self {
            outside,
            frame: PictureGeometry { size, angle, sides },
            shared: false,
            scales: physical::model::axis_scales(angle, capture.pitch()),
        }
    }

    pub fn dimensions<'a>(openings: impl Iterator<Item = &'a Self>) -> [Option<f64>; 2] {
        let mut spans: [Vec<f64>; 2] = Default::default();
        for opening in openings {
            for (axis, values) in spans.iter_mut().enumerate() {
                let sides = &opening.frame.sides;
                if let (Some(a), Some(b)) = (sides[2 * axis], sides[2 * axis + 1]) {
                    values.push((b - a) * opening.scales[axis]);
                }
            }
        }
        // A single dark scene reaching the border must not set the opening for the roll.
        spans.map(|values| (values.len() >= 2).then(|| median(values)))
    }

    pub fn locate(&mut self, dimensions: [Option<f64>; 2]) {
        for (axis, dimension) in dimensions.into_iter().enumerate() {
            let Some(length) = dimension else { continue };
            let span = length / self.scales[axis];
            let low = axis * 2;
            let high = low + 1;
            let sides = self.frame.sides;
            match (sides[low], sides[high]) {
                (None, None) => continue,
                (None, Some(b)) => self.frame.sides[low] = Some(b - span),
                (Some(a), None) => self.frame.sides[high] = Some(a + span),
                // Within the rail fitter's own scatter, keep both local measurements.
                (Some(a), Some(b)) if (b - a - span).abs() > 4. => {
                    let [left, right] = self.losses(axis, [a, b - span], span);
                    if left < right {
                        self.frame.sides[high] = Some(a + span);
                    } else if right < left {
                        self.frame.sides[low] = Some(b - span);
                    }
                }
                _ => {}
            }
            self.shared = true;
        }
        self.trim();
    }

    /// If one side is really a dense subject, anchoring on it can leave
    /// transmitted material outside the opening. Count that loss for each pose.
    fn losses(&self, axis: usize, anchors: [f64; 2], span: f64) -> [usize; 2] {
        let mut lost = [0; 2];
        let point = self.coordinates();
        for (i, &dark) in self.outside.iter().enumerate() {
            if dark {
                continue;
            }
            let coordinate = point(i)[axis];
            for (count, low) in lost.iter_mut().zip(anchors) {
                *count += usize::from(coordinate < low - 1. || coordinate > low + span + 1.);
            }
        }
        lost
    }

    fn coordinates(&self) -> impl Fn(usize) -> [f64; 2] + use<> {
        let (s, c) = self.frame.angle.to_radians().sin_cos();
        let width = self.frame.size[0] as usize;
        move |i| {
            let x = (i % width) as f64 + 0.5;
            let y = (i / width) as f64 + 0.5;
            [x * c + y * s, y * c - x * s]
        }
    }

    fn trim(&mut self) {
        let [l, r, t, b] = self.frame.sides;
        let [w, h] = self.frame.size.map(f64::from);
        let width = r.zip(l).map_or(w, |(r, l)| r - l);
        let height = b.zip(t).map_or(h, |(b, t)| b - t);
        // Keep the observed contour near rounded corners. Along a straight
        // rail allow two cells of uncertainty, but don't follow darkness
        // through it into the picture. Missing sides cannot exclude anything.
        let corner = 0.12 * width.min(height);
        let point = self.coordinates();
        for (i, dark) in self.outside.iter_mut().enumerate() {
            if !*dark {
                continue;
            }
            let [x, y] = point(i);
            let dx = (x - l.unwrap_or(f64::NEG_INFINITY)).min(r.unwrap_or(f64::INFINITY) - x);
            let dy = (y - t.unwrap_or(f64::NEG_INFINITY)).min(b.unwrap_or(f64::INFINITY) - y);
            *dark = dx.min(dy) <= 2. || dx.max(dy) <= corner;
        }
    }

    pub fn window(&self, capture: &Capture, allowed: impl Fn(usize) -> bool) -> Option<Quad> {
        let [w, h] = capture.size.map(|v| v as usize);
        opening::inscribe(capture.size, self.frame.angle, |p| {
            let [x, y] = p.map(|v| v.floor() as isize);
            x >= 0
                && y >= 0
                && x < w as isize
                && y < h as isize
                && allowed(y as usize * w + x as usize)
        })
        .map(|q| q.map(|p| capture.source_point(p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opening(pitch: u32, x0: f64, angle: f64, subject: bool) -> Aperture {
        let size = [320, 240];
        let (mut scan, _, _) =
            super::super::tests::fixture(size, [0., 320., 0., 240.], None, false);
        scan.area = [24, 17, 320 * pitch, 240 * pitch].into();
        for (i, pixel) in scan.rgb.iter_mut().enumerate() {
            let x = (i % 320) as f64 + 0.5;
            let y = (i / 320) as f64 + 0.5;
            let [u, v] = project([x - x0, y - 120.], angle).map(|p| p * f64::from(pitch));
            let holder = u.abs() > 600. || v.abs() > 450.;
            let dense = subject && u < -440. && v.abs() < 330.;
            *pixel = if holder || dense {
                [10.; 3]
            } else {
                [8000.; 3]
            };
        }
        let bright = Base {
            mean: [20000f64.log2(); 3],
            spread: [0.125; 3],
        };
        Aperture::observe(&scan, Some(&bright))
    }

    #[test]
    fn dimensions_cross_raster_scales_without_sharing_position_or_rotation() {
        let left = opening(5, 140., -1.6, false);
        let right = opening(6, 180., 1.4, false);
        assert!(left.frame.angle < -1. && right.frame.angle > 1.);
        let dimensions = Aperture::dimensions([&left, &right].into_iter());
        for (size, expected) in dimensions.into_iter().zip([1200., 900.]) {
            assert!((size.unwrap() - expected).abs() < 6.);
        }
        let mut shifted = opening(5, 174., 0., true);
        // A dense subject creates a plausible but wrong left rail. The
        // unobscured right rail and common width recover the true one.
        assert!(shifted.frame.sides[0].unwrap() > 80.);
        shifted.locate(dimensions);
        assert!((shifted.frame.sides[0].unwrap() - 54.).abs() < 1.);
        assert!(shifted.outside[120 * 320 + 50]);
        assert!(!shifted.outside[120 * 320 + 66]);
        let mut clipped = opening(5, 100., 0., false);
        assert!(clipped.frame.sides[0].is_none());
        clipped.locate(dimensions);
        assert!((clipped.frame.sides[0].unwrap() + 20.).abs() < 1.);
        assert_eq!(Aperture::dimensions([&right].into_iter()), [None; 2]);
    }
}
