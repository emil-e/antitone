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
    pixels: BufferImage,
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
    /// Adopt a submitted buffer for explicit low-level recording.
    pub fn adopt_submitted(&self, image: GpuImage) -> RecordedImage {
        RecordedImage::ready(self, image.pixels)
    }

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
}

impl RecordedImage {
    pub(super) fn deliver(
        self,
        queue: &antitone_gpu::submission::Queue,
        attachment: Option<Plan>,
    ) -> Result<GpuImage, Error> {
        let attachment = attachment
            .map(|plan| {
                self.context
                    .executor()
                    .prepare_compiled(self.context.device(), plan)
            })
            .transpose()?;
        let completion = if attachment.is_some() || self.has_pending_work() {
            let (completion, signal) = Completion::pending();
            self.submit(
                queue,
                |encoder| {
                    if let Some(target) = &attachment {
                        target.encode_work(self.context.device(), encoder, &[self.buffer()])?;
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
            pixels: self.pixels,
            texture: attachment.map(|target| target.output_texture().clone()),
            completion,
        })
    }
}
