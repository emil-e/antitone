//! File settings, metadata and bounded encoding. No photographic graph or GPU state.
#[cfg(any(test, all(feature = "gpu", feature = "raw")))]
use super::samples::Layout;
use super::{
    BlockOrder, ImageSize, RenderTarget, Result,
    samples::{FloatPrecision, Samples},
};
use crate::Error;
use std::fs;

mod exr;
mod jpeg;
mod tiff;
pub use exr::exr;
pub use jpeg::JpegQuality;
pub use tiff::tiff_encoded;
#[cfg(all(test, target_os = "macos"))]
pub(super) use {
    exr::{exr_blocks, exr_blocks_checked},
    tiff::{tiff_encoded_checked, tiff_encoded_ordered},
};

fn sample_mismatch() -> Error {
    Error::InvalidParameter("samples do not match the file encoding")
}

const MAX_WORKSPACE: u64 = 1 << 30;

fn workspace(size: ImageSize, rows: u32, bytes: u64, metadata: u64) -> Result<usize> {
    size.count()?;
    let count = u64::from(size.width) * u64::from(size.height.min(rows));
    // A band, prediction/compression scratch and the format's offset tables are bounded.
    if (count * bytes + metadata) * 3 > MAX_WORKSPACE {
        return Err(Error::Export(
            "codec band exceeds the current 1 GiB workspace budget".into(),
        ));
    }
    usize::try_from(count).map_err(|_| Error::NumericalOverflow)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Tiff,
    Jpeg(JpegQuality),
    Exr(FloatPrecision),
}

impl FileFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Tiff => "tif",
            Self::Jpeg(_) => "jpg",
            Self::Exr(_) => "exr",
        }
    }

    pub fn supports_target(self, target: RenderTarget) -> bool {
        match self {
            Self::Tiff => matches!(target, RenderTarget::Display(_)),
            Self::Jpeg(_) => matches!(target, RenderTarget::Display(display) if !display.is_hdr()),
            Self::Exr(_) => matches!(target, RenderTarget::SceneLinearAp0),
        }
    }

    #[cfg(any(test, all(feature = "gpu", feature = "raw")))]
    pub(crate) fn layout(self) -> Layout {
        match self {
            Self::Tiff => Layout::Rgb16,
            Self::Jpeg(_) => Layout::Rgb8,
            Self::Exr(precision) => Layout::Float(precision),
        }
    }

    pub(super) fn encode(
        self,
        file: &mut fs::File,
        size: ImageSize,
        target: RenderTarget,
        blocks: (BlockOrder, [u32; 2]),
        mut block: impl FnMut([u32; 2], [u32; 2]) -> Result<Samples>,
    ) -> Result<()> {
        match (self, target) {
            (Self::Tiff, RenderTarget::Display(target)) => {
                tiff::encode(file, size, target, blocks, &mut block)
            }
            (Self::Jpeg(quality), RenderTarget::Display(target)) => {
                jpeg::encode(file, size, target, quality, blocks.1, &mut block)
            }
            (Self::Exr(precision), RenderTarget::SceneLinearAp0) => {
                exr::encode(file, size, precision, &mut block)
            }
            _ => unreachable!("the export plan admits only supported target and codec pairs"),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::export::OutputTarget;

    fn noise(x: u32, y: u32) -> [u16; 3] {
        let mut word = (u64::from(y) << 32) | u64::from(x);
        std::array::from_fn(|_| {
            word = word.wrapping_add(0x9e3779b97f4a7c15);
            let mut value = word;
            value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
            (value ^ (value >> 31)) as u16
        })
    }

    #[test]
    fn codecs_emit_compressed_data_before_requesting_later_bands_and_preserve_producer_errors() {
        let size = ImageSize {
            width: 513,
            height: 513,
        };
        // Coordinate-keyed noise makes one completed band's payload larger than metadata and
        // buffering. A full-frame packer cannot emit that payload before the producer fails.
        for order in [BlockOrder::RowMajor, BlockOrder::Spatial2x2] {
            let mut file = tempfile::tempfile().unwrap();
            let observer = file.try_clone().unwrap();
            let stop = match order {
                BlockOrder::RowMajor => 128,
                BlockOrder::Spatial2x2 => 256,
            };
            let mut visited = 0;
            let error = FileFormat::Tiff
                .encode(
                    &mut file,
                    size,
                    RenderTarget::Display(OutputTarget::Srgb),
                    (order, crate::export::BLOCK),
                    |origin, extent| {
                        visited += 1;
                        if origin[1] >= stop {
                            assert!(
                                observer.metadata().unwrap().len() > 32768,
                                "completed strips must reach the file before acquiring another band"
                            );
                            return Err(Error::Cancelled);
                        }
                        let samples = (origin[1]..origin[1] + extent[1])
                            .flat_map(|y| {
                                (origin[0]..origin[0] + extent[0]).map(move |x| noise(x, y))
                            })
                            .collect();
                        Ok(Samples::Rgb16(samples))
                    },
                )
                .unwrap_err();
            assert!(matches!(error, Error::Cancelled));
            assert!(visited > 1);
        }
        for precision in [FloatPrecision::Half, FloatPrecision::Full] {
            let mut file = tempfile::tempfile().unwrap();
            let observer = file.try_clone().unwrap();
            let error = FileFormat::Exr(precision)
                .encode(
                    &mut file,
                    size,
                    RenderTarget::SceneLinearAp0,
                    (BlockOrder::RowMajor, crate::export::BLOCK),
                    |origin, extent| {
                        if origin[1] >= 128 {
                            assert!(
                                observer.metadata().unwrap().len() > 32768,
                                "completed ZIP16 chunks must precede the next input band"
                            );
                            return Err(Error::Cancelled);
                        }
                        let floats = (origin[1]..origin[1] + extent[1]).flat_map(|y| {
                            (origin[0]..origin[0] + extent[0])
                                .map(move |x| noise(x, y).map(|v| f32::from(v) / 4096. - 4.))
                        });
                        Ok(match precision {
                            FloatPrecision::Half => Samples::F16(
                                floats.map(|rgb| rgb.map(half::f16::from_f32)).collect(),
                            ),
                            FloatPrecision::Full => Samples::F32(floats.collect()),
                        })
                    },
                )
                .unwrap_err();
            assert!(
                matches!(error, Error::Cancelled),
                "producer errors must survive the EXR callback boundary"
            );
        }
    }

    #[test]
    fn large_output_workspace_is_independent_of_frame_height_and_admits_gfx_sized_full_float() {
        for (rows, bytes) in [(128, 6), (256, 6), (128, 12)] {
            let gfx = workspace(
                ImageSize {
                    width: 11648,
                    height: 8736,
                },
                rows,
                bytes,
                10000,
            )
            .unwrap();
            let taller = workspace(
                ImageSize {
                    width: 11648,
                    height: 17472,
                },
                rows,
                bytes,
                20000,
            )
            .unwrap();
            assert_eq!(gfx, taller, "only one band's samples are retained");
            assert!((gfx as u64) * bytes < 40 << 20);
        }
        assert!(
            workspace(
                ImageSize {
                    width: i32::MAX as u32,
                    height: 128
                },
                128,
                12,
                0
            )
            .is_err()
        );
    }
}
