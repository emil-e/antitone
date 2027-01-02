//! Produce source-bearing image requests independently of their consuming command encoders.
use super::*;
use antitone_gpu::allocation::DeviceAllocationExt;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

fn fill_buffer(
    buffer: &wgpu::Buffer,
    source: &dyn Source,
    region: CellRegion,
    format: ImageFormat,
    pitch: u64,
) -> Result<(), Error> {
    let mut mapped = buffer
        .get_mapped_range_mut(..)
        .map_err(|error| Error::Gpu(error.to_string()))?;
    source.write_rows(region, format, pitch as usize, mapped.slice(..))?;
    drop(mapped);
    buffer.unmap();
    Ok(())
}

struct Upload {
    buffer: wgpu::Buffer,
    done: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl Upload {
    fn finish(self, device: &wgpu::Device) -> Result<wgpu::Buffer, Error> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // A blocking poll holds a device lock needed by surface presentation.
            device
                .poll(wgpu::PollType::Poll)
                .map_err(|error| Error::Gpu(error.to_string()))?;
            match self.done.recv_timeout(Duration::from_millis(1)) {
                Ok(Ok(())) => return Ok(self.buffer),
                Ok(Err(error)) => return Err(Error::Gpu(error.to_string())),
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(error) => {
                    return Err(Error::Gpu(format!("Texture upload completion: {error}")));
                }
            }
        }
    }
}

fn upload_source_texture(
    device: &wgpu::Device,
    queue: &antitone_gpu::submission::Queue,
    source: &dyn Source,
    layout: ImageLayout,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(),
) -> Result<Arc<ImageValue>, Error> {
    let format = layout.format;
    let texture = device.try_create_texture(&wgpu::TextureDescriptor {
        label: Some("materialized source image"),
        size: wgpu::Extent3d {
            width: layout.region.width,
            height: layout.region.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: match format {
            ImageFormat::Rgba16Uint => wgpu::TextureFormat::Rgba16Uint,
            ImageFormat::Rgba32Float => wgpu::TextureFormat::Rgba32Float,
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })?;
    // Alternate two strips: the CPU fills one while the GPU consumes the other.
    let row_bytes = (u64::from(layout.region.width) * format.pixel_bytes())
        .next_multiple_of(u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT));
    let rows = ((4 << 20) / row_bytes)
        .max(1)
        .min(u64::from(layout.region.height)) as u32;
    let started = Instant::now();
    let mut read_time = Duration::ZERO;
    let mut queue_time = Duration::ZERO;
    let mut uploads = std::collections::VecDeque::<Upload>::with_capacity(2);
    let transferred = (|| -> Result<(), Error> {
        for y in (0..layout.region.height).step_by(rows as usize) {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let region = CellRegion {
                y: layout.region.y + y as i32,
                height: rows.min(layout.region.height - y),
                ..layout.region
            };
            let buffer = if uploads.len() == 2 {
                uploads.pop_front().unwrap().finish(device)?
            } else {
                device.try_create_buffer(&wgpu::BufferDescriptor {
                    label: Some("source texture staging"),
                    size: row_bytes * u64::from(rows),
                    usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                })?
            };
            let reading = Instant::now();
            fill_buffer(&buffer, source, region, format, row_bytes)?;
            read_time += reading.elapsed();
            let submitting = Instant::now();
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_bytes as u32),
                        rows_per_image: None,
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: region.width,
                    height: region.height,
                    depth_or_array_layers: 1,
                },
            );
            let (send, done) = mpsc::sync_channel(1);
            let pending = queue.track();
            encoder.map_buffer_on_submit(&buffer, wgpu::MapMode::Write, .., move |result| {
                let _ = send.send(result);
                drop(pending);
            });
            queue.submit([encoder.finish()]);
            queue_time += submitting.elapsed();
            if y == 0 {
                log::debug!(format:? = format, bytes = layout.bytes(); "texture_source_upload_started");
            }
            uploads.push_back(Upload { buffer, done });
            progress();
        }

        Ok(())
    })();
    // Queued uploads own storage until completion, including cancellation
    // and a later read failure.
    for upload in uploads {
        upload.finish(device)?;
    }
    transferred?;
    log::debug!(
        format:? = format,
        bytes = layout.bytes(),
        cancelled = cancelled(),
        read_ms = read_time.as_secs_f64() * 1000.,
        submit_ms = queue_time.as_secs_f64() * 1000.,
        total_ms = started.elapsed().as_secs_f64() * 1000.;
        "texture_source_upload"
    );
    Ok(ImageValue::uploaded(ImageValue::texture(texture)))
}

impl Context {
    /// Acquire on the calling worker so a running calculation never waits on
    /// an upload queued to its own pool. The caller owns the transient lease.
    pub(crate) fn resident_source_texture(
        &self,
        queue: &antitone_gpu::submission::Queue,
        value: &Value,
        admit: impl FnOnce(ImageLayout) -> bool,
        retain: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Image<ImageLayout>>, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }

        let source = value.source().ok_or(Error::InvalidParameter(
            "texture materialization requires an acquired source image",
        ))?;
        let domain = value.domain();
        let layout = ImageLayout {
            domain,
            region: domain.finite()?,
            format: source.storage_format(),
            backing: ImageBacking::Texture,
        };
        let max_dimension = self.device.limits().max_texture_dimension_2d;
        if layout.region.width > max_dimension
            || layout.region.height > max_dimension
            || !admit(layout)
        {
            return Ok(None);
        }

        let Some(key) = value.output(layout.region)?.identity().cloned() else {
            return Ok(None);
        };
        let scope = self.materializations();
        let (pending, producer) = scope.claim_unit_for(
            key,
            Arc::new(layout),
            super::super::materializations::RequestPolicy { retain },
        );
        if let Some(producer) = producer {
            let stopped = || cancelled() && producer.cancel_when_unshared();
            let uploaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if stopped() {
                    return Err(Error::Cancelled);
                }
                let image = upload_source_texture(
                    &self.device,
                    queue,
                    source.as_ref(),
                    layout,
                    &stopped,
                    &|| {},
                )?;
                if stopped() {
                    return Err(Error::Cancelled);
                }
                Ok(image)
            }))
            .unwrap_or_else(|_| Err(Error::Gpu("source texture upload panicked".into())));
            producer.complete(uploaded);
        }
        super::unit::wait_image(pending, cancelled, &|| {}).map(Some)
    }

    pub fn materialize(
        &self,
        queue: &antitone_gpu::submission::Queue,
        scope: &Materializations,
        evaluation: Demand,
        format: ImageFormat,
        backing: ImageBacking,
    ) -> Result<ImageFuture<ImageLayout>, Error> {
        if backing == ImageBacking::Host {
            return Err(Error::InvalidParameter(
                "host values are produced by declared CPU units",
            ));
        }
        if !scope.belongs_to(self) {
            return Err(Error::InvalidParameter(
                "materializations belong to a different evaluation context",
            ));
        }
        let evaluation = self.bind(evaluation).with_materializations(scope.clone());
        let image = evaluation.job.image();
        let key = image
            .output(evaluation.job.region())?
            .identity()
            .cloned()
            .ok_or(Error::InvalidParameter(
                "materialization requires captured image content",
            ))?;
        let layout = ImageLayout {
            domain: image.domain(),
            region: evaluation.job.region(),
            format,
            backing,
        };
        let bytes = layout.bytes();
        let limits = self.device.limits();
        if (backing == ImageBacking::Buffer
            && (bytes > limits.max_buffer_size || bytes > limits.max_storage_buffer_binding_size))
            || (backing == ImageBacking::Texture
                && (layout.region.width > limits.max_texture_dimension_2d
                    || layout.region.height > limits.max_texture_dimension_2d))
        {
            return Err(Error::InvalidParameter(
                "image materialization exceeds GPU storage limits",
            ));
        }
        let source = image.operation().source();
        if backing == ImageBacking::Texture && source.is_none() {
            return Err(Error::InvalidParameter(
                "texture materialization requires an acquired source image",
            ));
        }
        if format == ImageFormat::Rgba16Uint
            && source
                .as_ref()
                .is_none_or(|source| source.storage_format() != format)
        {
            return Err(Error::InvalidParameter(
                "image has no lossless unsigned 16-bit representation",
            ));
        }
        if let Some(image) = scope.find_for::<ImageLayout>(
            &key,
            |stored| stored.supplies(layout),
            evaluation.request_policy(),
        ) {
            return Ok(image);
        }
        let context = self.clone();
        let products = scope.clone();
        let queue = queue.clone();

        Ok(scope.obtain_for(
            key,
            Arc::new(layout),
            bytes,
            evaluation.request_policy(),
            move || async move {
                worker::run(move |stop, progress| {
                    if stop.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let image = if let Some(source) = source {
                        match backing {
                            ImageBacking::Host => unreachable!(),
                            ImageBacking::Buffer => {
                                let buffer =
                                    context.device.try_create_buffer(&wgpu::BufferDescriptor {
                                        label: Some("materialized source image"),
                                        size: bytes,
                                        usage: wgpu::BufferUsages::STORAGE
                                            | wgpu::BufferUsages::COPY_SRC
                                            | wgpu::BufferUsages::COPY_DST,
                                        mapped_at_creation: true,
                                    })?;
                                let pitch = u64::from(layout.region.width) * format.pixel_bytes();
                                fill_buffer(
                                    &buffer,
                                    source.as_ref(),
                                    layout.region,
                                    format,
                                    pitch,
                                )?;
                                ImageValue::uploaded(ImageValue::new(buffer))
                            }
                            ImageBacking::Texture => upload_source_texture(
                                &context.device,
                                &queue,
                                source.as_ref(),
                                layout,
                                &|| stop.is_cancelled(),
                                progress,
                            )?,
                        }
                    } else {
                        let working = RunWorkingSet::default();
                        let worker = Worker {
                            context: &context,
                            queue: &queue,
                            scope: &products,
                            working: &working,
                            cancelled: &|| stop.is_cancelled(),
                            progress,
                        };
                        let image = worker.materialize_image(
                            &evaluation,
                            layout,
                            &mut WorkCounts::default(),
                        )?;
                        working.finish_gpu()?;
                        image
                    };
                    if stop.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    Ok(image)
                })
                .await
                .map_err(|_| Error::Gpu("image materialization worker panicked".into()))?
            },
        ))
    }
}
