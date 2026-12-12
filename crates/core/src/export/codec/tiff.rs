//! TIFF scanline encoding and its direct block callback adapter.
use super::workspace;
use crate::{
    Error,
    export::{
        BlockOrder, CALLBACK_BLOCK, FileFormat, ImageSize, Overwrite, Plan, RenderTarget, Result,
        Samples, Scanlines, failure, tile_bands,
    },
    export_timing::timed,
    profiles,
    rendering::OutputTarget,
};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};
use tiff::{
    encoder::{
        Rational, TiffEncoder,
        compression::{CompressionAlgorithm, Deflate, DeflateLevel},
    },
    tags::{
        CompressionMethod, PhotometricInterpretation, Predictor, ResolutionUnit, SampleFormat, Tag,
    },
};

struct Icc(&'static [u8]);

impl tiff::encoder::TiffValue for Icc {
    const BYTE_LEN: u8 = 1;
    const FIELD_TYPE: tiff::tags::Type = tiff::tags::Type::UNDEFINED;

    fn count(&self) -> usize {
        self.0.len()
    }

    fn data(&self) -> std::borrow::Cow<'_, [u8]> {
        std::borrow::Cow::Borrowed(self.0)
    }
}

const STRIP_ROWS: u32 = 8;

pub(super) fn encode(
    file: &mut fs::File,
    size: ImageSize,
    target: OutputTarget,
    scanlines: &mut Scanlines<'_>,
) -> Result<()> {
    let strips = size.height.div_ceil(STRIP_ROWS) as usize;
    let count = workspace(size, STRIP_ROWS, 6, strips as u64 * 8)?;

    let mut buffered = BufWriter::new(file);
    let mut encoder = TiffEncoder::new(&mut buffered).map_err(failure)?;
    // ImageEncoder::write_strip does not enable compression in tiff 0.11.3. The public
    // directory API lets each predicted strip use the same crate's Deflate implementation.
    let mut directory = encoder.image_directory().map_err(failure)?;
    directory
        .write_tag(Tag::ImageWidth, size.width)
        .map_err(failure)?;
    directory
        .write_tag(Tag::ImageLength, size.height)
        .map_err(failure)?;
    directory
        .write_tag(Tag::BitsPerSample, &[16u16; 3][..])
        .map_err(failure)?;
    directory
        .write_tag(Tag::Compression, CompressionMethod::Deflate.to_u16())
        .map_err(failure)?;
    directory
        .write_tag(Tag::Predictor, Predictor::Horizontal.to_u16())
        .map_err(failure)?;
    directory
        .write_tag(
            Tag::PhotometricInterpretation,
            PhotometricInterpretation::RGB.to_u16(),
        )
        .map_err(failure)?;
    directory
        .write_tag(Tag::SamplesPerPixel, 3u16)
        .map_err(failure)?;
    directory
        .write_tag(Tag::RowsPerStrip, STRIP_ROWS)
        .map_err(failure)?;
    directory
        .write_tag(Tag::SampleFormat, &[SampleFormat::Uint.to_u16(); 3][..])
        .map_err(failure)?;
    directory
        .write_tag(Tag::XResolution, Rational { n: 1, d: 1 })
        .map_err(failure)?;
    directory
        .write_tag(Tag::YResolution, Rational { n: 1, d: 1 })
        .map_err(failure)?;
    directory
        .write_tag(Tag::ResolutionUnit, ResolutionUnit::None)
        .map_err(failure)?;
    directory
        .write_tag(Tag::Unknown(34675), Icc(profiles::icc(target)))
        .map_err(failure)?;
    directory
        .write_tag(Tag::Software, "Antitone 0.1")
        .map_err(failure)?;

    let mut offsets = Vec::with_capacity(strips);
    let mut lengths = Vec::with_capacity(strips);
    let mut predicted = Vec::with_capacity(count * 6);
    let mut compressed = Vec::new();

    for top in (0..size.height).step_by(STRIP_ROWS as usize) {
        let rows = STRIP_ROWS.min(size.height - top);
        predicted.clear();
        for _ in 0..rows {
            let mut previous = [0u16; 3];
            for pixel in scanlines.row::<u16>()? {
                for channel in 0..3 {
                    predicted.extend_from_slice(
                        &pixel[channel].wrapping_sub(previous[channel]).to_ne_bytes(),
                    );
                    previous[channel] = pixel[channel];
                }
            }
        }
        compressed.clear();
        timed!(
            FileEncode,
            Deflate::with_level(DeflateLevel::Fast)
                .write_to(&mut compressed, &predicted)
                .map_err(failure)
        )?;
        let offset = directory
            .write_data(compressed.as_slice())
            .map_err(failure)?;
        offsets.push(
            u32::try_from(offset)
                .map_err(|_| Error::Export("TIFF offset exceeds classic TIFF range".into()))?,
        );
        lengths.push(u32::try_from(compressed.len()).map_err(|_| Error::NumericalOverflow)?);
    }

    directory
        .write_tag(Tag::StripOffsets, offsets.as_slice())
        .map_err(failure)?;
    directory
        .write_tag(Tag::StripByteCounts, lengths.as_slice())
        .map_err(failure)?;
    directory.finish().map_err(failure)?;
    timed!(FileFlush, buffered.flush().map_err(failure))
}

/// Encode supplied target RGB16 codes, with matching ICC and atomic destination safety.
/// The callback receives bounded block origin/extent and returns row-major codes.
/// This encoder performs no photographic processing or display rendering.
pub fn tiff_encoded(
    path: &Path,
    size: ImageSize,
    target: OutputTarget,
    overwrite: Overwrite,
    block: impl FnMut([u32; 2], [u32; 2]) -> Result<Vec<[u16; 3]>>,
) -> Result<()> {
    tiff_encoded_checked(
        (path, overwrite),
        size,
        target,
        (BlockOrder::RowMajor, CALLBACK_BLOCK),
        block,
        || Ok(()),
    )
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn tiff_encoded_ordered(
    path: &Path,
    size: ImageSize,
    target: OutputTarget,
    overwrite: Overwrite,
    order: BlockOrder,
    block: impl FnMut([u32; 2], [u32; 2]) -> Result<Vec<[u16; 3]>>,
) -> Result<()> {
    tiff_encoded_checked(
        (path, overwrite),
        size,
        target,
        (order, CALLBACK_BLOCK),
        block,
        || Ok(()),
    )
}

pub(crate) fn tiff_encoded_checked(
    (path, overwrite): (&Path, Overwrite),
    size: ImageSize,
    target: OutputTarget,
    layout: (BlockOrder, [u32; 2]),
    mut block: impl FnMut([u32; 2], [u32; 2]) -> Result<Vec<[u16; 3]>>,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let bands = tile_bands(size, layout, |origin, extent| {
        block(origin, extent).map(Samples::Rgb16)
    });
    Plan::new(RenderTarget::Display(target), FileFormat::Tiff)?.write(
        (path, overwrite),
        size,
        bands,
        before_publish,
    )
}
