use super::*;
use crate::editor::ml;
pub(super) fn resource() -> Result<PathBuf, Error> {
    ml::model_path("seg.pt").map_err(runtime_error)
}
pub(super) struct Predictor(tch::CModule);
impl Predictor {
    pub(super) fn open(path: &Path) -> Result<Self, Error> {
        ml::load(path).map(Self).map_err(runtime_error)
    }
    pub(super) fn predict(&mut self, data: Vec<f32>) -> Result<Vec<f32>, Error> {
        let _guard = tch::no_grad_guard();
        let input = tch::Tensor::from_slice(&data)
            .reshape([1, 3, INPUT as i64, INPUT as i64])
            .to_device(ml::device());
        ml::forward(
            &self.0,
            &[input],
            &[1, CLASSES as i64, OUTPUT as i64, OUTPUT as i64],
        )
        .map_err(runtime_error)
    }
}
