//! Captured processing and sample-storage choices, independent of file encoding.

use crate::{Error, evaluation::Value, geometry::Composition, rendering::OutputTarget};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SampleEncoding {
    LinearFloat,
    Rgb8(OutputTarget),
    Rgb16(OutputTarget),
}

pub(crate) enum OutputBlock {
    Linear(Vec<[f32; 4]>),
    Rgb8 {
        target: OutputTarget,
        pixels: Vec<[u8; 3]>,
    },
    Rgb16 {
        target: OutputTarget,
        pixels: Vec<[u16; 3]>,
    },
}

impl OutputBlock {
    pub(super) fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Linear(pixels) => {
                if let Some(pixel) = pixels
                    .iter()
                    .find(|pixel| pixel[3] < 0. || pixel.iter().any(|channel| !channel.is_finite()))
                {
                    return Err(Error::Gpu(format!(
                        "processing reconstruction invalid contributing input/support marker={}",
                        pixel[3],
                    )));
                }
                Ok(())
            }
            Self::Rgb8 { .. } | Self::Rgb16 { .. } => Ok(()),
        }
    }
}

/// A complete calculation and its output footprint. Publication rights stay with the consumer.
pub(crate) struct Request {
    pub definition: Value,
    pub composition: Composition,
    pub encoding: SampleEncoding,
}
