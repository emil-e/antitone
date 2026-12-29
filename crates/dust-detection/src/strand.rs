//! Score existing nominees using the frozen local gate and a two-view context verifier.

use super::nomination::Nomination;

mod pixels;

pub const BATCH: usize = 24;
pub const LOCAL_SIDE: usize = 96;
#[cfg(feature = "search")]
pub use antitone_dinov2::DUST_SIDE as CONTEXT_SIDE;
#[cfg(not(feature = "search"))]
pub const CONTEXT_SIDE: usize = 210;
pub const LOCAL_FEATURES: usize = 154;

/// Inference only. Preprocessing, gate admission, and restoration of nominee order
/// are shared regardless of the inference runtime. Embeddings can stay on-device.
pub trait Predictor {
    type Embedding;

    fn local(&self, patches: Vec<u8>, count: usize) -> Result<Vec<f32>, String>;
    fn embed(&self, views: Vec<f32>) -> Result<Self::Embedding, String>;
    fn verify(
        &self,
        local: Vec<f32>,
        detail: Self::Embedding,
        context: Self::Embedding,
        count: usize,
    ) -> Result<Vec<f32>, String>;
}

fn check(cancelled: &impl Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("Cancelled".into())
    } else {
        Ok(())
    }
}

/// Read native-resolution linear camera RGB in the nomination's active-relative frame.
pub fn scores(
    predictor: &impl Predictor,
    nomination: &Nomination,
    read: impl Fn([u32; 2], [u32; 2]) -> Result<Vec<[f32; 4]>, String>,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<f64>, String> {
    let nominees = &nomination.candidates;
    if nominees.is_empty() {
        return Ok(vec![]);
    }

    check(&cancelled)?;
    let views = pixels::Views::prepare(nomination, read, &cancelled)?;
    let points = nominees
        .iter()
        .map(|p| {
            let [x, y] = p.point;
            Some([
                x.checked_sub(views.origin[0])?,
                y.checked_sub(views.origin[1])?,
            ])
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("Strand nominee precedes the search window")?;
    let mut survivors = Vec::new();
    let mut out = vec![-1.; points.len()];

    for (batch, points) in points.chunks(BATCH).enumerate() {
        check(&cancelled)?;
        let mut patches = Vec::with_capacity(points.len() * 3 * LOCAL_SIDE * LOCAL_SIDE);
        for &point in points {
            views.detail.local(point, &mut patches);
        }

        let values = predictor.local(patches, points.len())?;
        let (rows, remainder) = values.as_chunks::<{ LOCAL_FEATURES + 1 }>();
        if rows.len() != points.len() || !remainder.is_empty() {
            return Err("Unexpected local dust inference output layout".into());
        }
        for (i, row) in rows.iter().enumerate() {
            if row[LOCAL_FEATURES] > 0. {
                survivors.push((batch * BATCH + i, row[..LOCAL_FEATURES].to_vec()));
            }
        }
    }

    for group in survivors.chunks(BATCH) {
        check(&cancelled)?;
        let embed = |wide| {
            let samples = BATCH * 3 * CONTEXT_SIDE * CONTEXT_SIDE;
            let mut images = Vec::with_capacity(samples);
            for &(index, _) in group {
                let point = points[index];
                if wide {
                    views.context.view(point.map(|x| x / 4), &mut images);
                } else {
                    views.detail.view(point, &mut images);
                }
            }

            // Use the verifier's fixed batch size for both views.
            images.resize(samples, 0.);
            predictor.embed(images)
        };
        let detail = embed(false)?;
        check(&cancelled)?;
        let context = embed(true)?;
        let local = group
            .iter()
            .flat_map(|(_, v)| v.iter().copied())
            .collect::<Vec<_>>();
        let scores = predictor.verify(local, detail, context, group.len())?;
        if scores.len() != group.len() {
            return Err("Unexpected strand verifier output layout".into());
        }
        for ((index, _), score) in group.iter().zip(scores) {
            out[*index] = f64::from(score);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_gate_survivors_reach_both_context_views_and_keep_their_nominee_slots() {
        struct Model {
            local_count: Cell<usize>,
            embeds: Cell<usize>,
        }

        impl Predictor for Model {
            type Embedding = usize;

            fn local(&self, patches: Vec<u8>, count: usize) -> Result<Vec<f32>, String> {
                assert_eq!(patches.len(), count * 3 * LOCAL_SIDE * LOCAL_SIDE);
                let start = self.local_count.get();
                self.local_count.set(start + count);
                let mut values = vec![0.; count * (LOCAL_FEATURES + 1)];
                let (rows, _) = values.as_chunks_mut::<{ LOCAL_FEATURES + 1 }>();
                for (i, row) in rows.iter_mut().enumerate() {
                    let index = start + i;
                    row[0] = index as f32;
                    if [1, BATCH].contains(&index) {
                        row[LOCAL_FEATURES] = 1.;
                    }
                }
                Ok(values)
            }

            fn embed(&self, views: Vec<f32>) -> Result<Self::Embedding, String> {
                assert_eq!(views.len(), BATCH * 3 * CONTEXT_SIDE * CONTEXT_SIDE);
                assert!(
                    views[2 * 3 * CONTEXT_SIDE * CONTEXT_SIDE..]
                        .iter()
                        .all(|&x| x == 0.)
                );
                let pass = self.embeds.get();
                self.embeds.set(pass + 1);
                Ok(pass)
            }

            fn verify(
                &self,
                local: Vec<f32>,
                detail: usize,
                context: usize,
                count: usize,
            ) -> Result<Vec<f32>, String> {
                assert_eq!((detail, context, count), (0, 1, 2));
                assert_eq!(local.len(), count * LOCAL_FEATURES);
                assert_eq!([local[0], local[LOCAL_FEATURES]], [1., BATCH as f32]);
                Ok(vec![0.4, -0.5])
            }
        }

        let model = Model {
            local_count: Cell::new(0),
            embeds: Cell::new(0),
        };
        let nominees: Vec<_> = (0..=BATCH)
            .map(|x| crate::Candidate {
                point: [x as u32, 1],
                features: vec![],
            })
            .collect();
        let scores = scores(
            &model,
            &Nomination {
                size: [32, 8],
                origin: [0; 2],
                candidates: nominees,
                samples: std::array::from_fn(|_| vec![0.3f64.ln()]),
            },
            |_, _| Ok(vec![[0.3; 4]; 32 * 8]),
            || false,
        )
        .unwrap();

        let mut expected = vec![-1.; BATCH + 1];
        expected[1] = f64::from(0.4_f32);
        expected[BATCH] = -0.5;
        assert_eq!(scores, expected);
    }
}
