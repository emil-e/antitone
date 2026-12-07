use super::super::{device, input, output};
use antitone_dust_detection::strand::{BATCH, CONTEXT_SIDE, LOCAL_FEATURES, LOCAL_SIDE, Predictor};
use burn::tensor::Tensor;

#[allow(dead_code, unused_variables, clippy::all)]
mod local {
    include!(concat!(env!("OUT_DIR"), "/inference/local.rs"));
}
#[allow(dead_code, clippy::all)]
mod dino {
    include!(concat!(env!("OUT_DIR"), "/inference/dino.rs"));
}
#[allow(dead_code, clippy::all)]
mod verify {
    include!(concat!(env!("OUT_DIR"), "/inference/verify.rs"));
}

pub(super) struct Models {
    local: local::Model,
    dino: dino::Model,
    verifier: verify::Model,
}

impl Models {
    pub(super) fn load() -> Self {
        let device = device();
        Self {
            local: local::Model::from_embedded(device),
            dino: dino::Model::from_embedded(device),
            verifier: verify::Model::from_embedded(device),
        }
    }
}

impl Predictor for Models {
    type Embedding = Tensor<3>;

    fn local(&self, patches: Vec<u8>, count: usize) -> Result<Vec<f32>, String> {
        let mut pixels: Vec<f32> = patches.into_iter().map(f32::from).collect();
        pixels.resize(BATCH * 3 * LOCAL_SIDE * LOCAL_SIDE, 0.);
        let patches = input(pixels, [BATCH, 3, LOCAL_SIDE, LOCAL_SIDE], device());
        let mut values = output(self.local.forward(patches), [BATCH, LOCAL_FEATURES + 1])?;
        values.truncate(count * (LOCAL_FEATURES + 1));
        Ok(values)
    }

    fn embed(&self, views: Vec<f32>) -> Result<Self::Embedding, String> {
        let patches = input(views, [BATCH, 3, CONTEXT_SIDE, CONTEXT_SIDE], device());
        Ok(self.dino.forward(patches))
    }

    fn verify(
        &self,
        mut local: Vec<f32>,
        detail: Self::Embedding,
        context: Self::Embedding,
        count: usize,
    ) -> Result<Vec<f32>, String> {
        local.resize(BATCH * LOCAL_FEATURES, 0.);
        let local = input(local, [BATCH, LOCAL_FEATURES], device());
        let mut values = output(self.verifier.forward(local, detail, context), [BATCH])?;
        values.truncate(count);
        Ok(values)
    }
}
