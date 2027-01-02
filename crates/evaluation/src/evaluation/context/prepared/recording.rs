//! Explicit recordings can be reused or retried by a caller that owns downstream encoding.
use super::*;
use std::sync::Mutex;

/// A drawable buffer and the work that may still be needed to initialize it.
pub struct RecordedImage {
    context: Context,
    pixels: BufferImage,
    pending: Mutex<Option<Producer>>,
}

impl RecordedImage {
    fn new(context: &Context, pixels: BufferImage, pending: Option<Producer>) -> Self {
        Self {
            context: context.clone(),
            pixels,
            pending: Mutex::new(pending),
        }
    }

    /// Buffer handle for encoding a dependent use. Call `submit` to initialize any pending work
    /// before the dependent commands execute.
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.pixels
    }

    /// Weak references to the physical image inputs held by this pending recording.
    /// Nothing is retained by the observation itself.
    pub fn pending_image_inputs(&self) -> Vec<std::sync::Weak<ImageValue>> {
        self.inspect_recording(|pending| {
            pending.map_or_else(Vec::new, |recorded| {
                recorded.image_inputs().map(Arc::downgrade).collect()
            })
        })
    }

    pub fn has_pending_work(&self) -> bool {
        self.pending.lock().unwrap().is_some()
    }

    /// Declared slot bytes of a pending recording, not its native allocation peak.
    pub fn pending_work_bytes(&self) -> Option<u64> {
        self.inspect_recording(|pending| pending.map(Recorded::scheduled_bytes))
    }

    /// Inspect a generated input bound by the pending recording. This does not publish it.
    pub fn pending_generated_input(
        &self,
        operation: impl FnMut(&RetainedKey) -> bool,
    ) -> Option<Image<ImageLayout>> {
        self.inspect_recording(|pending| {
            let input = pending?.cached_image_for_operation(operation)?;
            Some(Image {
                identity: input.key.clone(),
                descriptor: input.descriptor.clone().downcast().ok()?,
                image: input.image().clone(),
            })
        })
    }

    pub fn context(&self) -> &Context {
        &self.context
    }

    #[cfg(test)]
    pub(crate) fn pixels(&self) -> &BufferImage {
        &self.pixels
    }

    /// Bind this buffer as an argument. If it is pending, submit its producer before
    /// executing any separately recorded consumer, or encode the consumer in `submit`.
    pub fn supplied(&self, definition: &Value, region: CellRegion) -> Result<SuppliedImage, Error> {
        SuppliedImage::from_buffer(definition, region, self.pixels.clone())
    }

    /// Keep the recording exclusive until the combined submission owns it. A
    /// downstream encoding failure leaves the image still available to record.
    pub fn submit<E, N, F>(
        &self,
        queue: &antitone_gpu::submission::Queue,
        encode: E,
        notification: N,
    ) -> Result<(), Error>
    where
        E: FnOnce(&mut wgpu::CommandEncoder) -> Result<(), Error>,
        N: FnOnce() -> F,
        F: FnOnce() + Send + 'static,
    {
        self.context.submit_image(
            queue,
            &self.pixels,
            &mut self.pending.lock().unwrap(),
            encode,
            notification,
        )
    }

    pub(super) fn inspect_recording<T>(&self, inspect: impl FnOnce(Option<&Recorded>) -> T) -> T {
        let pending = self.pending.lock().unwrap();
        inspect(pending.as_ref().map(|producer| &producer.commands))
    }
}

impl Preparation {
    pub(super) fn record(self, context: &Context) -> Result<RecordedImage, Error> {
        if !self.can_record() {
            return Err(Error::InvalidParameter(
                "image preparation requires production before recording",
            ));
        }

        self.resolve_programs(context, Compilation::Allow)?;
        let (pixels, pending) = self.record_compiled(context)?;
        Ok(RecordedImage::new(context, pixels, pending))
    }
}

impl Context {
    pub fn record(
        &self,
        evaluation: Demand,
        scope: Materializations,
        supplied: Vec<SuppliedImage>,
    ) -> Result<Recorded, Error> {
        self.recording(evaluation, scope, supplied, None)
    }

    pub fn record_to_texture(
        &self,
        evaluation: Demand,
        scope: Materializations,
        supplied: Vec<SuppliedImage>,
        texture: &wgpu::Texture,
        write: TextureWrite,
    ) -> Result<Recorded, Error> {
        self.recording(evaluation, scope, supplied, Some((texture, write)))
    }

    fn recording(
        &self,
        evaluation: Demand,
        scope: Materializations,
        supplied: Vec<SuppliedImage>,
        attachment: Option<(&wgpu::Texture, TextureWrite)>,
    ) -> Result<Recorded, Error> {
        if !scope.belongs_to(self) {
            return Err(Error::InvalidParameter(
                "materializations belong to a different evaluation context",
            ));
        }
        let job = self
            .bind(evaluation)
            .job
            .with_supplied(supplied.into())
            .with_materializations(scope.clone());
        let plan = if let Some((texture, write)) = attachment {
            job.texture_plan(texture, write)?
        } else {
            let region = job.region();
            let [width, height] = job.tiling().tile;
            if width < region.width || height < region.height {
                return Err(Error::InvalidParameter(
                    "record-only execution requires one bounded tile",
                ));
            }
            job.probe(region)?
        };
        Executor::with_scope(self.programs.clone(), scope).prepare(self.device(), plan)
    }

    /// Adopt a submitted buffer for explicit low-level recording.
    pub fn adopt_submitted(&self, image: GpuImage) -> RecordedImage {
        RecordedImage::new(self, image.pixels, None)
    }

    /// Adopt already initialized float RGBA storage for binding at a later image request.
    pub fn import_buffer(&self, buffer: wgpu::Buffer) -> Result<RecordedImage, Error> {
        if buffer.size() == 0
            || !buffer.size().is_multiple_of(16)
            || !buffer.usage().contains(wgpu::BufferUsages::STORAGE)
        {
            return Err(Error::InvalidParameter(
                "imported image requires float RGBA buffer storage",
            ));
        }
        Ok(RecordedImage::new(self, buffer.into(), None))
    }

    /// Use a previously produced buffer-backed image without recording another evaluation.
    pub fn adopt_ready_image(&self, image: Image<ImageLayout>) -> Result<RecordedImage, Error> {
        if image.descriptor.format != ImageFormat::Rgba32Float {
            return Err(Error::InvalidParameter(
                "drawable image requires float RGBA storage",
            ));
        }
        Ok(RecordedImage::new(self, image.try_into()?, None))
    }

    /// Record a drawable result using resident arguments without starting worker production.
    /// A request needing acquisition or CPU work is rejected; arguments are local to the recording.
    pub fn record_image(
        &self,
        mut evaluation: Demand,
        supplied: Vec<SuppliedImage>,
    ) -> Result<RecordedImage, Error> {
        evaluation.job = evaluation.job.with_supplied(supplied.into());
        self.prepare_image(evaluation)?.record(self)
    }
}
