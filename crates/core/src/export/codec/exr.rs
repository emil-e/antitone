//! OpenEXR scanline encoding and its direct-call adapters.
use super::workspace;
use crate::{
    export::{
        BlockOrder, CALLBACK_BLOCK, ExrPrecision, FileFormat, FloatPrecision, ImageSize, Overwrite,
        Plan, RenderTarget, Result, Scanlines, SceneEncoding, failure, scanlines::Sample,
        tile_bands,
    },
    export_timing::timed,
};
use exr::{
    block::{UncompressedBlock, writer::ChunksWriter},
    io::Data,
    meta::{
        BlockDescription,
        attribute::{ChannelDescription, Chromaticities, SampleType},
        header::Header,
    },
    prelude::*,
};
use glam::DVec3;
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};

pub(super) fn encode(
    file: &mut fs::File,
    size: ImageSize,
    precision: FloatPrecision,
    scanlines: &mut Scanlines<'_>,
) -> Result<()> {
    match precision {
        FloatPrecision::Half => write_chunks::<half::f16>(file, size, scanlines),
        FloatPrecision::Full => write_chunks::<f32>(file, size, scanlines),
    }
}

trait FloatSample: Data + Sample {
    const KIND: SampleType;
}

impl FloatSample for half::f16 {
    const KIND: SampleType = SampleType::F16;
}

impl FloatSample for f32 {
    const KIND: SampleType = SampleType::F32;
}

fn write_chunks<T: FloatSample>(
    file: &mut fs::File,
    size: ImageSize,
    scanlines: &mut Scanlines<'_>,
) -> Result<()> {
    const CHUNK_ROWS: u32 = 16;
    let count = workspace(
        size,
        CHUNK_ROWS,
        3 * T::BYTE_SIZE as u64,
        u64::from(size.height.div_ceil(CHUNK_ROWS)) * 16,
    )?;
    let mut samples: [Vec<T>; 3] = timed!(
        FrameAllocation,
        std::array::from_fn(|_| vec![T::default(); count])
    );

    let channels = ["B", "G", "R"]
        .into_iter()
        .map(|name| ChannelDescription::named(name, T::KIND))
        .collect();
    let mut header = Header::new(
        "scene-linear AP0".into(),
        (size.width as usize, size.height as usize),
        channels,
    )
    .with_encoding(
        exr::compression::Compression::ZIP16,
        BlockDescription::ScanLines,
        LineOrder::Increasing,
    );
    header.shared_attributes.chromaticities = Some(Chromaticities {
        red: Vec2(0.7347, 0.2653),
        green: Vec2(0., 1.),
        blue: Vec2(0.0001, -0.0770),
        white: Vec2(0.32168, 0.33767),
    });

    let mut producer_error = None;
    let mut buffered = BufWriter::new(file);
    let result = timed!(
        FileEncode,
        exr::block::write(
            &mut buffered,
            vec![header].into_iter().collect(),
            true,
            |meta, writer| {
                let mut compressor = writer.sequential_blocks_compressor(&meta);
                for (index, placeholder) in meta.collect_ordered_blocks(|index| UncompressedBlock {
                    index,
                    data: Vec::new(),
                }) {
                    let location = placeholder.index;
                    let top = location.pixel_position.y();
                    let width = size.width as usize;
                    for row in 0..location.pixel_size.height() {
                        let pixels = match scanlines.row::<T>() {
                            Ok(pixels) => pixels,
                            Err(error) => {
                                producer_error = Some(error);
                                return Err(exr::error::Error::Aborted);
                            }
                        };
                        let offset = row * width;
                        timed!(FormatPack, {
                            for (i, &[r, g, b]) in pixels.iter().enumerate() {
                                samples[0][offset + i] = r;
                                samples[1][offset + i] = g;
                                samples[2][offset + i] = b;
                            }
                        });
                    }
                    let mut line_error = None;
                    let raw = UncompressedBlock::from_lines(
                        &meta.headers[0].channels,
                        location,
                        |line| {
                            let channel = 2 - line.location.channel;
                            let row = (line.location.position.y() - top) * width;
                            let result =
                                line.write_samples_from_slice(&samples[channel][row..row + width]);
                            if let Err(error) = result {
                                line_error = Some(error);
                            }
                        },
                    );
                    if let Some(error) = line_error {
                        return Err(error);
                    }
                    compressor.compress_block(index, raw)?;
                }
                Ok(())
            },
        )
    );

    if let Some(error) = producer_error {
        return Err(error);
    }
    result.map_err(failure)?;
    timed!(FileFlush, buffered.flush().map_err(failure))
}

pub fn exr(
    path: &Path,
    size: ImageSize,
    precision: ExrPrecision,
    overwrite: Overwrite,
    mut pixel: impl FnMut(u32, u32) -> Result<DVec3>,
) -> Result<()> {
    exr_blocks(path, size, precision, overwrite, |origin, extent| {
        let mut values = Vec::with_capacity((extent[0] * extent[1]) as usize);
        for row in origin[1]..origin[1] + extent[1] {
            for x in origin[0]..origin[0] + extent[0] {
                values.push(pixel(x, row)?);
            }
        }
        Ok(values)
    })
}

pub(crate) fn exr_blocks(
    path: &Path,
    size: ImageSize,
    precision: ExrPrecision,
    overwrite: Overwrite,
    block: impl FnMut([u32; 2], [u32; 2]) -> Result<Vec<DVec3>>,
) -> Result<()> {
    exr_blocks_checked((path, overwrite), size, precision, block, || Ok(()))
}

pub(crate) fn exr_blocks_checked(
    (path, overwrite): (&Path, Overwrite),
    size: ImageSize,
    precision: ExrPrecision,
    mut block: impl FnMut([u32; 2], [u32; 2]) -> Result<Vec<DVec3>>,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let encoding = SceneEncoding::new(precision);
    let bands = tile_bands(
        size,
        (BlockOrder::RowMajor, CALLBACK_BLOCK),
        |origin, extent| encoding.pack(block(origin, extent)?.into_iter().map(Ok)),
    );
    Plan::new(RenderTarget::SceneLinearAp0, FileFormat::Exr(precision))?.write(
        (path, overwrite),
        size,
        bands,
        before_publish,
    )
}
