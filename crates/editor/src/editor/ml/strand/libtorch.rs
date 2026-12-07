use super::super::{device, forward, load, model_path};
use antitone_dust_detection::strand::{BATCH, CONTEXT_SIDE, LOCAL_FEATURES, LOCAL_SIDE, Predictor};
use tch::{CModule, Tensor};

pub(super) struct Models {
    local: CModule,
    dino: CModule,
    verify: CModule,
}

impl Models {
    pub(super) fn load() -> Result<Self, String> {
        let model = |name| load(&model_path(name)?);
        Ok(Self {
            local: model("local.pt")?,
            dino: model("dino.pt")?,
            verify: model("verify.pt")?,
        })
    }
}

fn tensor<T: tch::kind::Element>(values: &[T], shape: &[i64]) -> Tensor {
    Tensor::from_slice(values)
        .reshape(shape)
        .to_device(device())
}

impl Predictor for Models {
    type Embedding = Tensor;

    fn local(&self, patches: Vec<u8>, count: usize) -> Result<Vec<f32>, String> {
        let _guard = tch::no_grad_guard();
        let count = count as i64;
        let side = LOCAL_SIDE as i64;
        forward(
            &self.local,
            &[tensor(&patches, &[count, 3, side, side])],
            &[count, (LOCAL_FEATURES + 1) as i64],
        )
    }

    fn embed(&self, views: Vec<f32>) -> Result<Self::Embedding, String> {
        let _guard = tch::no_grad_guard();
        let side = CONTEXT_SIDE as i64;
        let y = self
            .dino
            .forward_ts(&[tensor(&views, &[BATCH as i64, 3, side, side])])
            .map_err(|e| e.to_string())?;
        if y.size() != [BATCH as i64, 2, 384] {
            return Err("Invalid DINO output".into());
        }
        Ok(y)
    }

    fn verify(
        &self,
        local: Vec<f32>,
        detail: Tensor,
        context: Tensor,
        count: usize,
    ) -> Result<Vec<f32>, String> {
        let _guard = tch::no_grad_guard();
        let count = count as i64;
        forward(
            &self.verify,
            &[
                tensor(&local, &[count, LOCAL_FEATURES as i64]),
                detail.narrow(0, 0, count),
                context.narrow(0, 0, count),
            ],
            &[count],
        )
    }
}
