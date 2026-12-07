use super::*;
use crate::editor::ml;
use std::sync::{Arc, Mutex};
use tch::{CModule, Tensor};
mod pixels;
const BATCH: usize = 24;
struct Models {
    local: CModule,
    dino: CModule,
    verify: CModule,
}
#[derive(Default, Clone)]
pub(in crate::editor) struct StrandModels(Arc<Mutex<Option<Arc<Models>>>>);
impl StrandModels {
    fn load(&self) -> Result<Arc<Models>, String> {
        let mut slot = self.0.lock().map_err(|_| "Strand model load interrupted")?;
        if let Some(m) = slot.as_ref() {
            return Ok(m.clone());
        }
        let model = |n| ml::load(&ml::model_path(n)?);
        let m = Arc::new(Models {
            local: model("local.pt")?,
            dino: model("dino.pt")?,
            verify: model("verify.pt")?,
        });
        *slot = Some(m.clone());
        Ok(m)
    }
}
pub(in crate::editor) fn check_dust_runtime() -> Result<(), String> {
    let _guard = tch::no_grad_guard();
    let m = StrandModels::default().load()?;
    let v = ml::forward(
        &m.local,
        &[Tensor::zeros(
            [24, 3, 96, 96],
            (tch::Kind::Uint8, ml::device()),
        )],
        &[24, 155],
    )?;
    let a = m
        .dino
        .forward_ts(&[Tensor::zeros(
            [24, 3, 210, 210],
            (tch::Kind::Float, ml::device()),
        )])
        .map_err(|e| e.to_string())?
        .narrow(0, 0, 1);
    ml::forward(
        &m.verify,
        &[tensor(&v[..154], &[1, 154]), a.shallow_clone(), a],
        &[1],
    )?;
    Ok(())
}
fn check(cancel: &Cancellation) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("Cancelled".into())
    } else {
        Ok(())
    }
}
fn tensor<T: tch::kind::Element>(v: &[T], shape: &[i64]) -> Tensor {
    Tensor::from_slice(v).reshape(shape).to_device(ml::device())
}
pub(super) fn scores(
    cache: &StrandModels,
    source: &crate::scan::DevelopedSource,
    crop: [[f64; 2]; 4],
    nominees: &[antitone_dust_detection::Candidate],
    cancel: &Cancellation,
) -> Result<Vec<f64>, String> {
    if nominees.is_empty() {
        return Ok(vec![]);
    }
    check(cancel)?;
    let m = cache.load()?;
    let _guard = tch::no_grad_guard();
    let views = pixels::Views::prepare(source, crop, cancel)?;
    let points = nominees
        .iter()
        .map(|p| [p.point[0] - views.origin[0], p.point[1] - views.origin[1]])
        .collect::<Vec<_>>();
    let mut survivors = Vec::new();
    let mut out = vec![-1.; points.len()];
    for (batch, pp) in points.chunks(BATCH).enumerate() {
        check(cancel)?;
        let mut patches = Vec::with_capacity(pp.len() * 3 * 96 * 96);
        for &p in pp {
            views.detail.local(p, &mut patches)
        }
        let n = pp.len() as i64;
        let values = ml::forward(&m.local, &[tensor(&patches, &[n, 3, 96, 96])], &[n, 155])?;
        for (i, row) in values.as_chunks::<155>().0.iter().enumerate() {
            if row[154] > 0. {
                survivors.push((batch * BATCH + i, row[..154].to_vec()));
            }
        }
    }
    for group in survivors.chunks(BATCH) {
        check(cancel)?;
        let embed = |wide: bool| -> Result<Tensor, String> {
            let mut images = Vec::with_capacity(BATCH * 3 * 210 * 210);
            for (idx, _) in group {
                let p = points[*idx];
                if wide {
                    views.context.view(p.map(|x| x / 4), &mut images)
                } else {
                    views.detail.view(p, &mut images)
                }
            }
            // The exported transformer's positional prefix has a fixed batch dimension.
            images.resize(BATCH * 3 * 210 * 210, 0.);
            let input = tensor(&images, &[24, 3, 210, 210]);
            let y = m.dino.forward_ts(&[input]).map_err(|e| e.to_string())?;
            if y.size() != [24, 2, 384] {
                return Err("Invalid DINO output".into());
            }
            Ok(y.narrow(0, 0, group.len() as i64))
        };
        let a = embed(false)?;
        check(cancel)?;
        let b = embed(true)?;
        let local = group
            .iter()
            .flat_map(|(_, v)| v.iter().copied())
            .collect::<Vec<_>>();
        let n = group.len() as i64;
        let y = ml::forward(&m.verify, &[tensor(&local, &[n, 154]), a, b], &[n])?;
        for ((idx, _), value) in group.iter().zip(y) {
            out[*idx] = f64::from(value);
        }
    }
    Ok(out)
}
