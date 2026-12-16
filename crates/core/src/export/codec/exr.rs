//! OpenEXR scanline encoding and its direct-call adapters.
use super::{MAX_WORKSPACE, workspace};
use crate::{
    export::{
        BlockOrder, CALLBACK_BLOCK, ExrPrecision, FileFormat, FloatPrecision, ImageSize, Overwrite,
        Plan, RenderTarget, Result, Scanlines, SceneEncoding, failure, scanlines::Sample,
        write_tiles,
    },
    export_timing::timed,
};
use exr::{
    block::{UncompressedBlock, enumerate_ordered_header_block_indices, writer::ChunksWriter},
    io::Data,
    meta::{
        BlockDescription, Headers,
        attribute::{ChannelDescription, Chromaticities, SampleType},
        header::Header,
    },
    prelude::*,
};
use glam::DVec3;
use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    thread::available_parallelism,
};

const CHUNK_ROWS: u32 = 16;
const MAX_BATCH_CHUNKS: usize = 8;
const MAX_BATCH_BYTES: u64 = 16 << 20;
const MAX_WORKERS: usize = 4;

pub(super) fn encode(
    file: &mut fs::File,
    size: ImageSize,
    precision: FloatPrecision,
    scanlines: &mut Scanlines<'_>,
) -> Result<()> {
    let workers = available_parallelism()
        .map_or(1, |cpus| cpus.get().saturating_sub(1))
        .clamp(1, MAX_WORKERS);
    match precision {
        FloatPrecision::Half => write_chunks::<half::f16>(file, size, scanlines, workers),
        FloatPrecision::Full => write_chunks::<f32>(file, size, scanlines, workers),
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
    workers: usize,
) -> Result<()> {
    let chunk_count = size.height.div_ceil(CHUNK_ROWS);
    let index_bytes = u64::from(chunk_count) * 16;
    let bytes_per_pixel = 3 * T::BYTE_SIZE as u64;
    let count = workspace(size, CHUNK_ROWS, bytes_per_pixel, index_bytes)?;
    let batch = ZipBatch::new(
        workers,
        chunk_count,
        count as u64 * bytes_per_pixel,
        index_bytes,
    );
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
                let mut pending = Vec::with_capacity(batch.capacity);
                for (index, location) in enumerate_ordered_header_block_indices(&meta.headers) {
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
                    pending.push((index, raw));
                    if pending.len() == batch.capacity {
                        batch.write(&meta.headers, writer, &mut pending)?;
                    }
                }
                batch.write(&meta.headers, writer, &mut pending)
            },
        )
    );

    if let Some(error) = producer_error {
        return Err(error);
    }
    result.map_err(failure)?;
    timed!(FileFlush, buffered.flush().map_err(failure))
}

// Compression owns only a bounded batch of pixel bytes. The caller stays on the
// producer thread, and only the ordered writer touches chunk offsets and the file.
struct ZipBatch {
    capacity: usize,
    pool: Option<ThreadPool>,
}

impl ZipBatch {
    fn new(workers: usize, chunks: u32, chunk_bytes: u64, index_bytes: u64) -> Self {
        let capacity = Self::capacity(chunks, chunk_bytes, index_bytes);
        let workers = workers.min(capacity);
        let pool = if workers > 1 {
            ThreadPoolBuilder::new()
                .num_threads(workers)
                .thread_name(|index| format!("EXR ZIP {index}"))
                .build()
                .ok()
        } else {
            None
        };
        let capacity = if pool.is_some() { capacity } else { 1 };
        Self { capacity, pool }
    }

    fn capacity(chunks: u32, chunk_bytes: u64, index_bytes: u64) -> usize {
        // workspace() has already admitted one chunk. Keep room for the planar
        // input, compressor scratch/output and offsets even on very wide frames.
        let bytes = (MAX_WORKSPACE / 3 - index_bytes).min(MAX_BATCH_BYTES);
        ((bytes / chunk_bytes).max(1) as usize)
            .min(chunks as usize)
            .min(MAX_BATCH_CHUNKS)
    }

    fn write(
        &self,
        headers: &Headers,
        writer: &mut impl ChunksWriter,
        pending: &mut Vec<(usize, UncompressedBlock)>,
    ) -> exr::error::UnitResult {
        if pending.is_empty() {
            return Ok(());
        }
        if let Some(pool) = &self.pool {
            let compressed = pool.install(|| {
                pending
                    .par_drain(..)
                    .map(|(index, block)| {
                        block.compress_to_chunk(headers).map(|chunk| (index, chunk))
                    })
                    .collect::<exr::error::Result<Vec<_>>>()
            })?;
            for (index, chunk) in compressed {
                writer.write_chunk(index, chunk)?;
            }
        } else {
            for (index, block) in pending.drain(..) {
                writer.write_chunk(index, block.compress_to_chunk(headers)?)?;
            }
        }
        Ok(())
    }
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
    write_tiles(
        Plan::new(RenderTarget::SceneLinearAp0, FileFormat::Exr(precision))?,
        (path, overwrite),
        size,
        (BlockOrder::RowMajor, CALLBACK_BLOCK),
        |origin, extent| encoding.pack(block(origin, extent)?.into_iter().map(Ok)),
        before_publish,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Error, export::Samples};

    #[test]
    fn zip_batch_capacity_bounds_full_and_partial_work() {
        let chunk = 11_648 * u64::from(CHUNK_ROWS) * 12;
        let offsets = 2048;
        assert_eq!(ZipBatch::capacity(1, chunk, offsets), 1);
        assert_eq!(ZipBatch::capacity(90, 50_000, offsets), MAX_BATCH_CHUNKS);
        assert_eq!(ZipBatch::capacity(90, chunk, offsets), 7);
        assert_eq!(ZipBatch::capacity(90, MAX_BATCH_BYTES, offsets), 1);
    }

    #[test]
    fn parallel_batches_write_identical_zip16_for_half_and_full() {
        let size = ImageSize {
            width: 113,
            height: CHUNK_ROWS * 19 + 3,
        };
        for precision in [FloatPrecision::Half, FloatPrecision::Full] {
            let write = |workers| {
                let mut file = tempfile::tempfile().unwrap();
                let mut row = 0;
                let mut next = || {
                    let y = row as f32;
                    row += 1;
                    let rgb =
                        (0..size.width).map(|x| [x as f32 / 15., -y / 73., (x ^ row) as f32 / 23.]);
                    Ok(match precision {
                        FloatPrecision::Half => {
                            Samples::F16(rgb.map(|v| v.map(half::f16::from_f32)).collect())
                        }
                        FloatPrecision::Full => Samples::F32(rgb.collect()),
                    })
                };
                let mut rows = Scanlines::new(size, &mut next);
                match precision {
                    FloatPrecision::Half => {
                        write_chunks::<half::f16>(&mut file, size, &mut rows, workers)
                    }
                    FloatPrecision::Full => {
                        write_chunks::<f32>(&mut file, size, &mut rows, workers)
                    }
                }
                .unwrap();
                assert_eq!(row, size.height);
                use std::io::{Read, Seek};
                file.rewind().unwrap();
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).unwrap();
                bytes
            };
            assert_eq!(write(1), write(4), "{precision:?}");
        }
    }

    #[test]
    fn producer_stop_in_a_partial_batch_preserves_destination() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("output.exr");
        fs::write(&path, b"previous export").unwrap();
        let size = ImageSize {
            width: 17,
            height: 2 * CHUNK_ROWS * MAX_BATCH_CHUNKS as u32,
        };
        let stop = CHUNK_ROWS * (MAX_BATCH_CHUNKS as u32 + 1) + 3;
        let mut row = 0;
        let result = write_tiles(
            Plan::new(
                RenderTarget::SceneLinearAp0,
                FileFormat::Exr(FloatPrecision::Full),
            )
            .unwrap(),
            (&path, Overwrite::Confirmed),
            size,
            (BlockOrder::RowMajor, [size.width, 1]),
            |_, _| {
                if row == stop {
                    return Err(Error::Cancelled);
                }
                row += 1;
                Ok(Samples::F32(vec![[0.25, -0.5, 2.]; size.width as usize]))
            },
            || panic!("a producer stop must not reach publication"),
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(row, stop);
        assert_eq!(fs::read(path).unwrap(), b"previous export");
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
