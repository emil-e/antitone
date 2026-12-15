use crate::strand::{BATCH, LOCAL_FEATURES, LOCAL_SIDE, Predictor};
use antitone_dinov2::Encoder;
use burn::tensor::{Device, Tensor, TensorData};

#[allow(dead_code, unused_variables, clippy::all)]
mod local {
    include!(concat!(env!("OUT_DIR"), "/inference/local.rs"));
}
#[allow(dead_code, clippy::all)]
mod verify {
    include!(concat!(env!("OUT_DIR"), "/inference/verify.rs"));
}

pub(super) struct Models {
    device: Device,
    local: local::Model,
    encoder: &'static Encoder,
    verifier: verify::Model,
}

impl Models {
    pub(super) fn load(encoder: &'static Encoder) -> Self {
        let device = encoder.device();
        Self {
            device: device.clone(),
            local: local::Model::from_embedded(device),
            encoder,
            verifier: verify::Model::from_embedded(device),
        }
    }

    fn input<const N: usize>(&self, data: Vec<f32>, shape: [usize; N]) -> Tensor<N> {
        Tensor::from_data(TensorData::new(data, shape), &self.device)
    }
}

impl Predictor for Models {
    type Embedding = Tensor<3>;

    fn local(&self, patches: Vec<u8>, count: usize) -> Result<Vec<f32>, String> {
        let mut pixels: Vec<f32> = patches.into_iter().map(f32::from).collect();
        pixels.resize(BATCH * 3 * LOCAL_SIDE * LOCAL_SIDE, 0.);
        let patches = self.input(pixels, [BATCH, 3, LOCAL_SIDE, LOCAL_SIDE]);
        let mut values = output(self.local.forward(patches), [BATCH, LOCAL_FEATURES + 1])?;
        values.truncate(count * (LOCAL_FEATURES + 1));
        Ok(values)
    }

    fn embed(&self, views: Vec<f32>) -> Result<Self::Embedding, String> {
        Ok(self.encoder.dust(views, BATCH))
    }

    fn verify(
        &self,
        mut local: Vec<f32>,
        detail: Self::Embedding,
        context: Self::Embedding,
        count: usize,
    ) -> Result<Vec<f32>, String> {
        local.resize(BATCH * LOCAL_FEATURES, 0.);
        let local = self.input(local, [BATCH, LOCAL_FEATURES]);
        let mut values = output(self.verifier.forward(local, detail, context), [BATCH])?;
        values.truncate(count);
        Ok(values)
    }
}

fn output<const N: usize>(tensor: Tensor<N>, expected: [usize; N]) -> Result<Vec<f32>, String> {
    if tensor.dims() != expected {
        return Err("Unexpected inference output shape".into());
    }
    let data = tensor.try_into_data().map_err(|error| error.to_string())?;
    let values = data
        .try_into_vec::<f32>()
        .map_err(|error| error.to_string())?;
    if values.iter().any(|value| !value.is_finite()) {
        return Err("Nonfinite inference output".into());
    }
    Ok(values)
}
