use super::{device, input, output};

#[allow(dead_code, clippy::all)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/inference/segformer-b0.rs"));
}

pub(in crate::editor) struct ClassifierModel(generated::Model);

impl ClassifierModel {
    pub(in crate::editor) fn load() -> Self {
        Self(generated::Model::from_embedded(device()))
    }

    pub(in crate::editor) fn logits(
        &self,
        data: Vec<f32>,
        side: usize,
        expected: [usize; 4],
    ) -> Result<Vec<f32>, String> {
        let pixels = input(data, [1, 3, side, side], device());
        output(self.0.forward(pixels), expected)
    }
}
