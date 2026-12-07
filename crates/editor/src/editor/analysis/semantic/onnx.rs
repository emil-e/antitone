use super::*;
use crate::editor::ml::onnx;
use ort::{session::Session, value::Tensor};
const MODEL: &[u8] = include_bytes!("../../../../../../assets/analysis/segformer-b0.onnx");
pub(super) struct Predictor(Session);
pub(super) fn resource() -> Result<PathBuf, Error> {
    onnx::resource().map_err(runtime_error)
}

impl Predictor {
    pub(super) fn open(library: &Path) -> Result<Self, Error> {
        let session = onnx::session(library)
            .map_err(runtime_error)?
            .commit_from_memory(MODEL)
            .map_err(runtime_error)?;
        Ok(Self(session))
    }

    pub(super) fn predict(&mut self, data: Vec<f32>) -> Result<Vec<f32>, Error> {
        let input = Tensor::from_array(([1, 3, INPUT, INPUT], data)).map_err(runtime_error)?;
        let output = self
            .0
            .run(ort::inputs!["pixels" => input])
            .map_err(runtime_error)?;
        if output.len() != 1 {
            return Err(runtime_error("expected one logits output"));
        }
        let (shape, logits) = output[0]
            .try_extract_tensor::<f32>()
            .map_err(runtime_error)?;
        if shape[..] != [1, CLASSES as i64, OUTPUT as i64, OUTPUT as i64] {
            return Err(runtime_error("unexpected logit raster"));
        }
        Ok(logits.to_vec())
    }
}
