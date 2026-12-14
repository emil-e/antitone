//! One DINOv2 ViT-S/14 encoder with geometry-specific position tables.

use burn::tensor::{Device, Tensor, TensorData};
use std::sync::{LazyLock, OnceLock};

#[allow(dead_code, clippy::all)]
mod backbone {
    include!(concat!(env!("OUT_DIR"), "/inference/backbone.rs"));
}

const PATCH: usize = 14;
pub const FEATURES: usize = 384;
pub const DUST_SIDE: usize = 210;
pub const PHOTO_SIDE: usize = 336;
pub const PHOTO_PATCH_SIDE: usize = PHOTO_SIDE / PATCH;

const DUST_TOKENS: usize = 1 + (DUST_SIDE / PATCH).pow(2);
pub const PHOTO_TOKENS: usize = 1 + PHOTO_PATCH_SIDE.pow(2);

/// Retains one lazily loaded backbone on the inference device, regardless of consumer geometry.
pub struct Encoder {
    device: &'static LazyLock<Device>,
    backbone: OnceLock<backbone::Model>,
    dust: OnceLock<Positions>,
    photo: OnceLock<Positions>,
}

impl Encoder {
    pub const fn new(device: &'static LazyLock<Device>) -> Self {
        Self {
            device,
            backbone: OnceLock::new(),
            dust: OnceLock::new(),
            photo: OnceLock::new(),
        }
    }

    pub fn device(&self) -> &Device {
        self.device
    }

    /// NCHW normalized views; returns the verifier's original [CLS, centre] pair per view.
    pub fn dust(&self, images: Vec<f32>, batch: usize) -> Tensor<3> {
        const CENTRE: usize = (DUST_TOKENS - 1) / 2 + 1;
        static TABLE: &[u8; DUST_TOKENS * FEATURES * 4] =
            include_bytes!("../model/position-210.f32");
        let positions = self
            .dust
            .get_or_init(|| Positions::load(TABLE, DUST_TOKENS, self.device()));
        let tokens = self.forward(images, [batch, 3, DUST_SIDE, DUST_SIDE], positions);
        let class = tokens.clone().slice([0..batch, 0..1, 0..FEATURES]);
        let centre = tokens.slice([0..batch, CENTRE..CENTRE + 1, 0..FEATURES]);

        Tensor::cat(vec![class, centre], 1)
    }

    /// One NCHW normalized view; returns the CLS token followed by all row-major patch tokens.
    pub fn photo(&self, image: Vec<f32>) -> Tensor<3> {
        static TABLE: &[u8; PHOTO_TOKENS * FEATURES * 4] =
            include_bytes!("../model/position-336.f32");
        let positions = self
            .photo
            .get_or_init(|| Positions::load(TABLE, PHOTO_TOKENS, self.device()));

        self.forward(image, [1, 3, PHOTO_SIDE, PHOTO_SIDE], positions)
    }

    fn forward(&self, images: Vec<f32>, shape: [usize; 4], positions: &Positions) -> Tensor<3> {
        let device = self.device();
        let backbone = self
            .backbone
            .get_or_init(|| backbone::Model::from_embedded(device));
        let input = Tensor::from_data(TensorData::new(images, shape), device);
        let prefix = positions.class.clone().repeat_dim(0, shape[0]);

        backbone.forward(input, positions.patches.clone(), prefix)
    }
}

struct Positions {
    class: Tensor<3>,
    patches: Tensor<3>,
}

impl Positions {
    fn load(bytes: &[u8], tokens: usize, device: &Device) -> Self {
        let (values, _) = bytes.as_chunks::<4>();
        let values = |range: std::ops::Range<usize>| {
            values[range]
                .iter()
                .copied()
                .map(f32::from_le_bytes)
                .collect::<Vec<_>>()
        };
        let class = TensorData::new(values(0..FEATURES), [1, 1, FEATURES]);
        let patches = TensorData::new(
            values(FEATURES..tokens * FEATURES),
            [1, tokens - 1, FEATURES],
        );

        Self {
            class: Tensor::from_data(class, device),
            patches: Tensor::from_data(patches, device),
        }
    }
}
