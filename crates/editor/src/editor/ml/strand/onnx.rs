use super::super::{model_path, onnx};
use antitone_dust_detection::strand::{BATCH, CONTEXT_SIDE, LOCAL_FEATURES, LOCAL_SIDE, Predictor};
use ort::{
    session::{Session, SessionOutputs},
    value::Tensor,
};
use std::sync::Mutex;

pub(super) struct Models {
    local: Mutex<Session>,
    dino: Mutex<Session>,
    verify: Mutex<Session>,
}

impl Models {
    pub(super) fn load() -> Result<Self, String> {
        let library = onnx::resource()?;
        let model = |name| {
            let path = model_path(name)?;
            onnx::session(&library)?
                .commit_from_file(&path)
                .map(Mutex::new)
                .map_err(|error| format!("Cannot load {}: {error}", path.display()))
        };
        Ok(Self {
            local: model("local.onnx")?,
            dino: model("dino.onnx")?,
            verify: model("verify.onnx")?,
        })
    }
}

fn outputs(values: SessionOutputs<'_>, expected: &[i64]) -> Result<Vec<f32>, String> {
    if values.len() != 1 {
        return Err("Expected one dust model output".into());
    }
    let (shape, scores) = values[0]
        .try_extract_tensor::<f32>()
        .map_err(|error| error.to_string())?;
    if &shape[..] != expected {
        return Err("Unexpected dust inference output layout".into());
    }
    if !scores.iter().all(|v| v.is_finite()) {
        return Err("Nonfinite dust inference output".into());
    }
    Ok(scores.to_vec())
}

impl Predictor for Models {
    type Embedding = Vec<f32>;

    fn local(&self, patches: Vec<u8>, count: usize) -> Result<Vec<f32>, String> {
        let input = Tensor::from_array(([count, 3, LOCAL_SIDE, LOCAL_SIDE], patches))
            .map_err(|error| error.to_string())?;
        let mut session = self
            .local
            .lock()
            .map_err(|_| "Local dust session interrupted")?;
        let values = session
            .run(ort::inputs![input])
            .map_err(|error| error.to_string())?;
        outputs(values, &[count as i64, (LOCAL_FEATURES + 1) as i64])
    }

    fn embed(&self, views: Vec<f32>) -> Result<Self::Embedding, String> {
        let input = Tensor::from_array(([BATCH, 3, CONTEXT_SIDE, CONTEXT_SIDE], views))
            .map_err(|error| error.to_string())?;
        let mut session = self.dino.lock().map_err(|_| "DINO session interrupted")?;
        let values = session
            .run(ort::inputs![input])
            .map_err(|error| error.to_string())?;
        outputs(values, &[BATCH as i64, 2, 384])
    }

    fn verify(
        &self,
        local: Vec<f32>,
        mut detail: Vec<f32>,
        mut context: Vec<f32>,
        count: usize,
    ) -> Result<Vec<f32>, String> {
        detail.truncate(count * 2 * 384);
        context.truncate(count * 2 * 384);
        let local = Tensor::from_array(([count, LOCAL_FEATURES], local))
            .map_err(|error| error.to_string())?;
        let detail =
            Tensor::from_array(([count, 2, 384], detail)).map_err(|error| error.to_string())?;
        let context =
            Tensor::from_array(([count, 2, 384], context)).map_err(|error| error.to_string())?;
        let mut session = self
            .verify
            .lock()
            .map_err(|_| "Dust verifier session interrupted")?;
        let values = session
            .run(ort::inputs![local, detail, context])
            .map_err(|error| error.to_string())?;
        outputs(values, &[count as i64])
    }
}
