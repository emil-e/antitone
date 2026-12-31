//! Queue-ready buffers and optional texture delivery. Only the buffer represents the Value.
use super::*;
use futures_channel::oneshot;
use futures_util::future::{BoxFuture, Either, FutureExt, Shared, ready};

/// Completion of work submitted for this delivery. A reused buffer with no new
/// commands is queue-ready and has no work of its own to wait for.
#[derive(Clone, Default)]
pub struct Completion(Option<Shared<BoxFuture<'static, ()>>>);

impl Completion {
    pub fn pending() -> (Self, impl FnOnce() + Send + 'static) {
        let (sender, receiver) = oneshot::channel();
        let done = receiver.map(|_| ()).boxed().shared();
        (Self(Some(done)), move || {
            let _ = sender.send(());
        })
    }

    pub fn in_flight(&self) -> bool {
        self.wait().now_or_never().is_none()
    }

    /// The device must be polled independently to run queue callbacks.
    pub fn wait(&self) -> impl Future<Output = ()> + Clone + Send + 'static + use<> {
        match &self.0 {
            Some(receiver) => Either::Left(receiver.clone()),
            None => Either::Right(ready(())),
        }
    }
}

/// A stable image lease, ready for subsequent work on the same queue.
pub struct GpuImage {
    pub(super) pixels: BufferImage,
    texture: Option<wgpu::Texture>,
    completion: Completion,
}

impl GpuImage {
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.pixels
    }

    pub fn supplied(&self, definition: &Value, region: CellRegion) -> Result<SuppliedImage, Error> {
        SuppliedImage::from_buffer(definition, region, self.pixels.clone())
    }

    pub fn texture(&self) -> Option<&wgpu::Texture> {
        self.texture.as_ref()
    }

    pub fn completion(&self) -> &Completion {
        &self.completion
    }
}

impl Context {
    pub(super) fn attachment(
        &self,
        evaluation: &Evaluation,
        compilation: Compilation,
    ) -> Result<Option<Plan>, Error> {
        let Some(write) = evaluation.texture else {
            return Ok(None);
        };
        let region = evaluation.job.region();
        let mut fragment = Fragment::with_programs(Some(self.programs.clone()));
        fragment.compilation = compilation;
        let input = PlannedImage {
            domain: evaluation.image().domain(),
            region,
            resource: fragment.resource(Storage::Input {
                slot: 0,
                bytes: u64::from(region.width) * u64::from(region.height) * 16,
                writable: false,
            }),
        };
        let target = PlannedImage {
            resource: fragment.resource(Storage::Texture(input.size())),
            ..input
        };
        Sampled::raster(&mut fragment, input).render(&mut fragment, target, write)?;
        let plan = Plan::from_work(fragment, target)?;
        Executor::admit(&self.device.limits(), &plan)?;
        self.programs
            .resolve(self.device(), &plan.tiles[0].fragment.work, compilation)?;
        Ok(Some(plan))
    }

    pub(super) fn deliver(
        &self,
        queue: &antitone_gpu::submission::Queue,
        (pixels, mut producer): (BufferImage, Option<Producer>),
        attachment: Option<Plan>,
    ) -> Result<GpuImage, Error> {
        let attachment = attachment
            .map(|plan| self.executor().prepare_compiled(self.device(), plan))
            .transpose()?;
        let completion = if attachment.is_some() || producer.is_some() {
            let (completion, signal) = Completion::pending();
            self.submit_image(
                queue,
                &pixels,
                &mut producer,
                |encoder| {
                    if let Some(target) = &attachment {
                        target.encode_work(self.device(), encoder, &[&pixels])?;
                    }
                    Ok(())
                },
                || signal,
            )?;
            completion
        } else {
            Completion::default()
        };
        Ok(GpuImage {
            pixels,
            texture: attachment.map(|target| target.output_texture().clone()),
            completion,
        })
    }

    /// Take the producer and publish only after the combined submission succeeds.
    pub(super) fn submit_image<F>(
        &self,
        queue: &antitone_gpu::submission::Queue,
        pixels: &BufferImage,
        producer: &mut Option<Producer>,
        encode: impl FnOnce(&mut wgpu::CommandEncoder) -> Result<(), Error>,
        notification: impl FnOnce() -> F,
    ) -> Result<(), Error>
    where
        F: FnOnce() + Send + 'static,
    {
        let device = self.device();
        let mut encoder = device.create_command_encoder(&Default::default());
        let encoded = producer
            .as_ref()
            .map(|work| {
                work.commands
                    .encode_result_owned(device, &mut encoder, pixels)
            })
            .transpose()?;
        encode(&mut encoder)?;
        let complete = notification();
        let (counts, resources) = encoded.map(|work| (work.counts, work.resources)).unzip();
        queue.submit_with_completion([encoder.finish()], move || {
            drop(resources);
            complete();
        });

        let retain = if let Some(producer) = producer.take() {
            producer.commands.submitted();
            producer.retain
        } else {
            false
        };
        if let (Some(mut counts), BufferImage::Produced(image)) = (counts, pixels) {
            counts.cost.materialize(&image.image);
        }
        pixels.submitted(&self.products, retain);
        Ok(())
    }
}
