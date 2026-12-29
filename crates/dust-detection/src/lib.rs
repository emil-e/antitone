//! Nominate and score dark marks in native-resolution, scene-linear AP1 transmission.
mod features;
mod filter;
mod model;
mod nomination;
pub use nomination::{Nomination, nominate};
mod peaks;
#[cfg(any(feature = "search", feature = "measure"))]
mod photo;
#[cfg(any(feature = "search", feature = "measure"))]
pub use photo::candidates;
#[cfg(feature = "search")]
pub mod search;
#[cfg(any(feature = "search", test))]
mod strand;
mod surround;

// Round below the inclusive calibration boundary so last-bit differences cannot drop it.
pub const CALIBRATED_SCORE: f64 = 3.83906;

#[derive(Debug)]
pub struct Suggestion {
    pub point: [u32; 2],
    pub score: f64,
}
/// A nominated source location and the measurements used for fitting or inference.
pub struct Candidate {
    pub point: [u32; 2],
    features: Vec<f32>,
}

impl Candidate {
    pub fn features(&self) -> &[f32] {
        &self.features
    }
}

pub fn rank(candidates: &[Candidate], minimum: f64) -> Vec<Suggestion> {
    let mut points: Vec<_> = candidates
        .iter()
        .map(|c| Suggestion {
            point: c.point,
            score: model::score(&c.features),
        })
        .filter(|s| s.score >= minimum)
        .collect();
    points.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut found: Vec<Suggestion> = Vec::new();
    for p in points {
        if found.iter().all(|other| {
            let dx = p.point[0].abs_diff(other.point[0]);
            let dy = p.point[1].abs_diff(other.point[1]);
            dx > 32 || dy > 32 || dx * dx + dy * dy > 32 * 32
        }) {
            found.push(p);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spots(
        size: [u32; 2],
        corners: [[f64; 2]; 4],
        light: impl Fn([u32; 2]) -> f32 + Sync,
        cancelled: impl Fn() -> bool + Sync,
    ) -> Result<Vec<Candidate>, String> {
        nominate(
            size,
            corners,
            |[x, y], [w, h]| {
                let mut output = Vec::new();
                for y in y..y + h {
                    for x in x..x + w {
                        output.push([light([x, y]); 4]);
                    }
                }
                Ok(output)
            },
            |[r, g, b, _]| [r, g, b],
            cancelled,
        )
        .map(|result| result.candidates)
    }

    #[test]
    fn rotated_crop_admits_native_centres_but_not_its_bounding_box_corners() {
        let size = [600, 400];
        let crop = [[300., 0.], [500., 200.], [300., 400.], [100., 200.]];
        let marks = [[301, 197], [168, 69]];
        let found = spots(
            size,
            crop,
            |point| if marks.contains(&point) { 0.01 } else { 0.3 },
            || false,
        )
        .unwrap();
        assert_eq!(
            rank(&found, f64::NEG_INFINITY)
                .iter()
                .map(|s| s.point)
                .collect::<Vec<_>>(),
            [marks[0]]
        );
    }

    #[test]
    fn shifted_crop_uses_ap1_for_spots_but_untransformed_camera_rgb_for_strand_contrast() {
        let spot = [92, 94];
        let result = nominate(
            [224, 224],
            [[13., 23.], [173., 23.], [173., 183.], [13., 183.]],
            |[x, y], [w, h]| {
                let mut pixels = Vec::new();
                for y in y..y + h {
                    for x in x..x + w {
                        let red = if [x, y] == spot { 0.01 } else { 0.3 };
                        pixels.push([red, 0.5, x as f32 + 256. * y as f32, 1.]);
                    }
                }
                Ok(pixels)
            },
            |[r, _, _, _]| [r; 3],
            || false,
        )
        .unwrap();
        assert_eq!(result.origin, [13, 23]);
        assert_eq!(result.size, [160, 160]);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].point, spot);
        assert_eq!(result.samples[1], vec![0.5_f64.ln(); 25]);
        let positions: Vec<_> = (23..183)
            .step_by(37)
            .flat_map(|y| {
                (13..173)
                    .step_by(37)
                    .map(move |x| f64::from(x + 256 * y).ln())
            })
            .collect();
        assert_eq!(result.samples[2], positions);
    }

    #[test]
    fn matching_neighbours_lower_the_rank_of_otherwise_identical_dark_spots() {
        let sites = [[121_u32, 151_u32], [355, 151], [424, 151]];
        let found = spots(
            [560, 300],
            [[0., 0.], [560., 0.], [560., 300.], [0., 300.]],
            |[x, y]| {
                let radius_squared = sites
                    .iter()
                    .map(|q| x.abs_diff(q[0]).pow(2) + y.abs_diff(q[1]).pow(2))
                    .min()
                    .unwrap();
                0.4 * (-0.8 * (-(radius_squared as f32) / 23.).exp()).exp()
            },
            || false,
        )
        .unwrap();
        let scored = rank(&found, f64::NEG_INFINITY);
        assert_eq!(scored.len(), 3);
        assert_eq!(scored[0].point, sites[0]);
        assert!(scored[0].score > scored[1].score);
    }

    #[test]
    fn cancellation_during_transmission_read_stops_nomination() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let stop = AtomicBool::new(false);
        let result = nominate(
            [256, 256],
            [[0., 0.], [256., 0.], [256., 256.], [0., 256.]],
            |_, [w, h]| {
                stop.store(true, Ordering::Relaxed);
                Ok(vec![[0.3; 4]; (w * h) as usize])
            },
            |[r, g, b, _]| [r, g, b],
            || stop.load(Ordering::Relaxed),
        );
        assert_eq!(result.err().as_deref(), Some("Cancelled"));
    }

    #[test]
    fn small_or_cancelled_search_does_not_read_pixels() {
        let crop = [[0., 0.], [500., 0.], [500., 400.], [0., 400.]];
        assert!(
            spots([100, 400], crop, |_| panic!(), || false)
                .unwrap()
                .is_empty()
        );
        assert!(spots([500, 400], crop, |_| panic!(), || true).is_err());
    }
}
