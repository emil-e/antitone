//! File settings, metadata and bounded encoding. No photographic graph or GPU state.
use super::{FloatPrecision, ImageSize, Layout, MAX_WORKSPACE, RenderTarget, Result, Scanlines};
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
    tiff::tiff_encoded_checked,
};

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
        rows: &mut Scanlines<'_>,
    ) -> Result<()> {
        match (self, target) {
            (Self::Tiff, RenderTarget::Display(target)) => tiff::encode(file, size, target, rows),
            (Self::Jpeg(quality), RenderTarget::Display(target)) => {
                jpeg::encode(file, size, target, quality, rows)
            }
            (Self::Exr(precision), RenderTarget::SceneLinearAp0) => {
                exr::encode(file, size, precision, rows)
            }
            _ => unreachable!("the export plan admits only supported target and codec pairs"),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::export::{
        Block, OutputTarget, Overwrite, Plan, Samples, write_blocks, write_callback,
    };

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
        for height in [128, 256] {
            let mut file = tempfile::tempfile().unwrap();
            let observer = file.try_clone().unwrap();
            let mut first = true;
            let mut bands = || {
                if !std::mem::take(&mut first) {
                    assert!(
                        observer.metadata().unwrap().len() > 32768,
                        "completed strips must reach the file before acquiring another band"
                    );
                    return Err(Error::Cancelled);
                }
                let samples = (0..height)
                    .flat_map(|y| (0..size.width).map(move |x| noise(x, y)))
                    .collect();
                Ok(Samples::Rgb16(samples))
            };
            let error = FileFormat::Tiff
                .encode(
                    &mut file,
                    size,
                    RenderTarget::Display(OutputTarget::Srgb),
                    &mut Scanlines::new(size, &mut bands),
                )
                .unwrap_err();
            assert!(matches!(error, Error::Cancelled));
        }
        for precision in [FloatPrecision::Half, FloatPrecision::Full] {
            let mut file = tempfile::tempfile().unwrap();
            let observer = file.try_clone().unwrap();
            let mut first = true;
            let mut bands = || {
                if !std::mem::take(&mut first) {
                    assert!(
                        observer.metadata().unwrap().len() > 32768,
                        "completed ZIP16 chunks must precede the next input band"
                    );
                    return Err(Error::Cancelled);
                }
                let floats = (0..128).flat_map(|y| {
                    (0..size.width).map(move |x| noise(x, y).map(|v| f32::from(v) / 4096. - 4.))
                });
                Ok(match precision {
                    FloatPrecision::Half => {
                        Samples::F16(floats.map(|rgb| rgb.map(half::f16::from_f32)).collect())
                    }
                    FloatPrecision::Full => Samples::F32(floats.collect()),
                })
            };
            let error = FileFormat::Exr(precision)
                .encode(
                    &mut file,
                    size,
                    RenderTarget::SceneLinearAp0,
                    &mut Scanlines::new(size, &mut bands),
                )
                .unwrap_err();
            assert!(
                matches!(error, Error::Cancelled),
                "producer errors must survive the EXR callback boundary"
            );
        }
    }

    #[test]
    fn file_bytes_do_not_depend_on_tile_shape_or_visit_order() {
        let size = ImageSize {
            width: 73,
            height: 39,
        };
        let directory = tempfile::tempdir().unwrap();
        let display = RenderTarget::Display(OutputTarget::Srgb);
        let scene = RenderTarget::SceneLinearAp0;
        for (format, target) in [
            (FileFormat::Jpeg(JpegQuality::default()), display),
            (FileFormat::Tiff, display),
            (FileFormat::Exr(FloatPrecision::Half), scene),
            (FileFormat::Exr(FloatPrecision::Full), scene),
        ] {
            let plan = Plan::new(target, format).unwrap();
            let samples = |[x, y]: [u32; 2], [w, h]: [u32; 2]| {
                let pixels = (y..y + h).flat_map(|row| (x..x + w).map(move |col| noise(col, row)));
                Ok(match format {
                    FileFormat::Jpeg(_) => {
                        Samples::Rgb8(pixels.map(|rgb| rgb.map(|v| v as u8)).collect())
                    }
                    FileFormat::Tiff => Samples::Rgb16(pixels.collect()),
                    FileFormat::Exr(FloatPrecision::Half) => Samples::F16(
                        pixels
                            .map(|rgb| rgb.map(|v| half::f16::from_f32(f32::from(v) / 4096. - 4.)))
                            .collect(),
                    ),
                    FileFormat::Exr(FloatPrecision::Full) => Samples::F32(
                        pixels
                            .map(|rgb| rgb.map(|v| f32::from(v) / 4096. - 4.))
                            .collect(),
                    ),
                })
            };
            let direct = directory.path().join("direct");
            write_callback(
                plan,
                (&direct, Overwrite::Confirmed),
                size,
                [32, 16],
                samples,
                || Ok(()),
            )
            .unwrap();
            let shuffled = directory.path().join("shuffled");
            // Start away from either axis, alternate rows, and finish with a clipped band.
            let mut blocks = (0..size.height).step_by(10).flat_map(|y| {
                let h = 10.min(size.height - y);
                [
                    ([29, y + 3], [44, h - 3]),
                    ([0, y], [29, 3]),
                    ([0, y + 3], [29, h - 3]),
                    ([29, y], [44, 3]),
                ]
            });
            write_blocks(
                plan,
                (&shuffled, Overwrite::Confirmed),
                size,
                10,
                || {
                    let (origin, extent) = blocks.next().unwrap();
                    Ok(Block {
                        origin,
                        extent,
                        samples: samples(origin, extent)?,
                    })
                },
                || Ok(()),
            )
            .unwrap();
            assert!(blocks.next().is_none());
            assert_eq!(
                fs::read(direct).unwrap(),
                fs::read(shuffled).unwrap(),
                "{format:?}"
            );
        }
    }

    #[test]
    fn codec_sample_workspace_counts_rows_not_frame_pixels() {
        for (rows, bytes) in [(8, 3), (8, 6), (16, 12)] {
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
            assert_eq!(gfx, rows as usize * 11648);
            assert_eq!(gfx, taller, "the codec reserves only one row group");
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
