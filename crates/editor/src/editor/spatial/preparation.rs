//! Shared acquisition and physical-region preparation, independent of consumer transactions.
use crate::editor::{Document, Error, source_sampling::Sampler};
use crate::{
    background,
    cancellation::Cancellation,
    scan_regions::{Evidence, FrameInput, SpatialWorkers},
    source::SourceProvider,
    spatial_metadata::Metadata,
};
use futures_util::StreamExt;
use std::sync::Arc;

pub(in crate::editor) enum Progress {
    Loading { completed: usize, total: usize },
    Detecting,
}

struct CapturedSource {
    input: crate::spatial_metadata::Input,
    grid: Arc<crate::scan::AnalysisInput>,
}

struct GeometryFrame {
    input: crate::spatial_metadata::Input,
    size: [u32; 2],
    rgb: Vec<[f32; 3]>,
}

fn geometry_frames(
    captures: Vec<CapturedSource>,
    workers: &SpatialWorkers,
    checkpoint: &(impl Fn() -> Result<(), String> + Sync),
) -> Result<Vec<GeometryFrame>, Error> {
    workers.map(captures, |capture| {
        geometry_frame(
            capture.input,
            capture.grid.size(),
            |index| capture.grid.pixel(index).map(|[r, g, b, _]| [r, g, b]),
            checkpoint,
        )
    })
}

/// Geometry uses the whole uncorrected raster, including dark holder/film sites.
/// Resample cell centres over the same active extent, rather than integer-striding
/// a 1024-wide grid and silently changing the detector's resolution or coordinate phase.
fn geometry_frame(
    input: crate::spatial_metadata::Input,
    source: [u32; 2],
    pixel_at: impl Fn(usize) -> Result<[f32; 3], Error>,
    checkpoint: &impl Fn() -> Result<(), String>,
) -> Result<GeometryFrame, Error> {
    let [_, _, width, height] = input.development.layout.active_area;
    let scale = (768. / f64::from(width.max(height))).min(1.);
    let size = [width, height].map(|v| (f64::from(v) * scale).round().max(1.) as u32);
    let mut rgb = Vec::with_capacity((size[0] * size[1]) as usize);
    for y in 0..size[1] {
        checkpoint().map_err(Error::Project)?;
        for x in 0..size[0] {
            let pixel = if size == source {
                pixel_at((y * source[0] + x) as usize)?
            } else {
                let position: [f64; 2] = std::array::from_fn(|axis| {
                    ((f64::from([x, y][axis]) + 0.5) * f64::from(source[axis])
                        / f64::from(size[axis])
                        - 0.5)
                        .clamp(0., f64::from(source[axis] - 1))
                });
                let low = position.map(|v| v.floor() as u32);
                let high: [u32; 2] =
                    std::array::from_fn(|axis| (low[axis] + 1).min(source[axis] - 1));
                let [dx, dy] = std::array::from_fn(|axis| position[axis] - f64::from(low[axis]));
                let at = |x, y| pixel_at((y * source[0] + x) as usize);
                let [a, b, c, d] = [
                    at(low[0], low[1])?,
                    at(high[0], low[1])?,
                    at(low[0], high[1])?,
                    at(high[0], high[1])?,
                ];
                std::array::from_fn(|channel| {
                    let upper = f64::from(a[channel]) * (1. - dx) + f64::from(b[channel]) * dx;
                    let lower = f64::from(c[channel]) * (1. - dx) + f64::from(d[channel]) * dx;
                    (upper * (1. - dy) + lower * dy) as f32
                })
            };
            rgb.push(pixel);
        }
    }
    Ok(GeometryFrame { input, size, rgb })
}

pub(in crate::editor) async fn prepare(
    document: Arc<Document>,
    sources: Arc<dyn SourceProvider>,
    samples: Sampler,
    initialization: Arc<crate::photo_acquisition::Initialization>,
    cancelled: Cancellation,
    mut progress: impl FnMut(Progress),
) -> Result<Option<Metadata>, Error> {
    let known = document.spatial_inputs_with(&initialization);
    let cached = document
        .spatial_metadata
        .matching(&document.project, &known);
    let total = document.project.sources.len();
    if cached.roll.is_some() || total == 0 {
        return Ok(Some(cached));
    }

    let mut frames = Vec::with_capacity(total);
    progress(Progress::Loading {
        completed: 0,
        total,
    });
    {
        let captures = futures_util::stream::iter(document.project.source_ids().map(|source| {
            capture_source(
                sources.clone(),
                &samples,
                &cancelled,
                &document,
                source,
                &initialization,
            )
        }))
        .buffered(2);
        let mut captures = std::pin::pin!(captures);
        while let Some(capture) = captures.next().await {
            let Some(capture) = capture? else {
                return Ok(None);
            };
            frames.push(capture);
            let completed = frames.len();
            if completed < total {
                progress(Progress::Loading { completed, total });
            }
        }
    }
    let metadata = {
        progress(Progress::Detecting);
        let inputs = document.spatial_inputs_with(&initialization);
        let retired = cancelled.clone();
        let Some(metadata) = background::compute(&cancelled, move || {
            let white_balance = inputs
                .iter()
                .min_by_key(|input| input.source.0)
                .ok_or(Error::UnusableSample("no roll development"))?
                .development.white_balance;
            let checkpoint = || {
                if retired.is_cancelled() {
                    Err("spatial preparation cancelled".into())
                } else {
                    Ok(())
                }
            };
            let workers = SpatialWorkers::new(frames.len());
            let started = std::time::Instant::now();
            let frames = geometry_frames(frames, &workers, &checkpoint)?;
            log::debug!(seconds = started.elapsed().as_secs_f64(), photos = frames.len(); "spatial geometry previews");
            let started = std::time::Instant::now();
            let frames = workers.map(frames, |frame| {
                checkpoint().map_err(Error::Project)?;
                let evidence = Evidence::observe(frame.size, &frame.rgb)?;
                FrameInput::new(frame.input, frame.size, frame.rgb, evidence)
            })?;
            log::debug!(seconds = started.elapsed().as_secs_f64(), photos = frames.len(); "spatial line discovery");
            let metadata = workers.prepare(frames, white_balance, checkpoint).map_err(Error::Project)?;
            if !metadata.matches_inputs(&document.project, &inputs) {
                return Err(Error::UnusableSample(
                    "source changed during spatial preparation",
                ));
            }
            Ok(metadata)
        })
        .await?
        else {
            return Ok(None);
        };
        metadata
    };
    Ok(Some(metadata))
}

async fn capture_source(
    sources: Arc<dyn SourceProvider>,
    sampler: &Sampler,
    cancelled: &Cancellation,
    document: &Document,
    source: crate::project::SourceId,
    initialization: &crate::photo_acquisition::Initialization,
) -> Result<Option<CapturedSource>, Error> {
    let Some(samples) = sampler
        .acquire(document, source, initialization, sources, cancelled)
        .await?
    else {
        return Ok(None);
    };
    let input = crate::spatial_metadata::Input {
        source,
        source_path: samples.key.file().path().to_path_buf(),
        development: samples.key.development().clone(),
        correction: None,
    };
    Ok(Some(CapturedSource {
        input,
        grid: samples.grid,
    }))
}

#[cfg(test)]
mod tests;
