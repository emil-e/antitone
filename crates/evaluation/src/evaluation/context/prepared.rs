//! Drawable image requests resolve together or retain their plans for worker execution.
use super::*;
use antitone_gpu::allocation::DeviceAllocationExt;

mod delivery;
pub use delivery::{Completion, GpuImage};
mod shared;
#[cfg(test)]
mod tests;

pub(in crate::evaluation) struct Preparation {
    evaluation: Evaluation,
    work: PreparedWork,
}

/// One optional attachment pass per requested buffer, in request order.
type Batch = Vec<(Preparation, Option<Plan>)>;

enum PreparedWork {
    Cached(Image<ImageLayout>),
    Gpu(Plan),
    Produce(Plan),
    Units,
}

/// A drawable buffer and the work that may still be needed to initialize it.
pub struct RecordedImage {
    context: Context,
    pixels: BufferImage,
    pending: std::sync::Mutex<Option<Recorded>>,
    retain_on_submit: bool,
}

impl RecordedImage {
    fn ready(context: &Context, pixels: BufferImage) -> Self {
        Self {
            context: context.clone(),
            pixels,
            pending: std::sync::Mutex::new(None),
            retain_on_submit: false,
        }
    }

    fn from_produced(context: &Context, image: Image<ImageLayout>) -> Result<Self, Error> {
        Ok(Self::ready(context, image.try_into()?))
    }

    /// Buffer handle for encoding a dependent use. Call `submit` to initialize any pending work
    /// before the dependent commands execute.
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.pixels
    }

    /// Weak references to the physical image inputs held by this pending recording.
    /// Nothing is retained by the observation itself.
    pub fn pending_image_inputs(&self) -> Vec<std::sync::Weak<ImageValue>> {
        let pending = self.pending.lock().unwrap();
        pending.as_ref().map_or_else(Vec::new, |recorded| {
            recorded.image_inputs().map(Arc::downgrade).collect()
        })
    }

    pub fn has_pending_work(&self) -> bool {
        self.pending.lock().unwrap().is_some()
    }

    /// Declared slot bytes of a pending recording, not its native allocation peak.
    pub fn pending_work_bytes(&self) -> Option<u64> {
        self.pending
            .lock()
            .unwrap()
            .as_ref()
            .map(Recorded::scheduled_bytes)
    }

    /// Inspect a generated input bound by the pending recording. This does not publish it.
    pub fn pending_generated_input(
        &self,
        operation: impl FnMut(&RetainedKey) -> bool,
    ) -> Option<Image<ImageLayout>> {
        let pending = self.pending.lock().unwrap();
        let input = pending.as_ref()?.cached_image_for_operation(operation)?;
        Some(Image {
            identity: input.key.clone(),
            descriptor: input.descriptor.clone().downcast().ok()?,
            image: input.image().clone(),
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
        let mut pending = self.pending.lock().unwrap();
        let device = self.context.device();
        let mut encoder = device.create_command_encoder(&Default::default());
        let encoded = pending
            .as_ref()
            .map(|recorded| recorded.encode_result_owned(device, &mut encoder, &self.pixels))
            .transpose()?;
        encode(&mut encoder)?;
        let complete = notification();
        let (counts, resources) = encoded.map(|work| (work.counts, work.resources)).unzip();
        queue.submit_with_completion([encoder.finish()], move || {
            drop(resources);
            complete();
        });

        if let Some(recorded) = pending.take() {
            recorded.submitted();
        }
        // Only the producer contributes a new retention request. Redrawing a
        // live image leaves its existing eligibility with the shared store.
        let retain = counts.is_some() && self.retain_on_submit;
        if let (Some(mut counts), BufferImage::Produced(image)) = (counts, &self.pixels) {
            counts.cost.materialize(&image.image);
        }
        self.pixels
            .submitted(&self.context.materializations(), retain);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn inspect_recording<T>(&self, inspect: impl FnOnce(Option<&Recorded>) -> T) -> T {
        inspect(self.pending.lock().unwrap().as_ref())
    }
}

impl Preparation {
    fn new(evaluation: Evaluation, work: PreparedWork) -> Self {
        Self { evaluation, work }
    }

    pub(in crate::evaluation) fn can_record(&self) -> bool {
        match &self.work {
            PreparedWork::Cached(_) => true,
            PreparedWork::Gpu(plan) => {
                Executor::validate_recording(plan).is_ok()
                    && (self.evaluation.texture.is_none()
                        || plan.recording_passes() < Plan::MAX_RECORDING_PASSES)
            }
            PreparedWork::Produce(_) | PreparedWork::Units => false,
        }
    }

    pub(in crate::evaluation) fn record(self, context: &Context) -> Result<RecordedImage, Error> {
        if !self.can_record() {
            return Err(Error::InvalidParameter(
                "image preparation requires production before recording",
            ));
        }

        self.resolve_programs(context, Compilation::Allow)?;
        self.record_compiled(context)
    }

    fn resolve_programs(&self, context: &Context, compilation: Compilation) -> Result<(), Error> {
        // prepare_image already admitted this plan against the device limits.
        if let PreparedWork::Gpu(plan) = &self.work {
            for tile in &plan.tiles {
                context
                    .programs
                    .resolve(context.device(), &tile.fragment.work, compilation)?;
            }
        }
        Ok(())
    }

    fn record_compiled(self, context: &Context) -> Result<RecordedImage, Error> {
        match self.work {
            PreparedWork::Cached(image) => RecordedImage::from_produced(context, image),
            PreparedWork::Gpu(plan) => {
                let root = self.evaluation.job.image();
                let region = self.evaluation.job.region();
                let commands = context
                    .executor()
                    .prepare_compiled(context.device(), plan)?;
                let pixels = BufferImage::recorded(root, region, output_buffer(context, region)?)?;
                Ok(RecordedImage {
                    context: context.clone(),
                    pixels,
                    pending: std::sync::Mutex::new(Some(commands)),
                    retain_on_submit: self.evaluation.retain,
                })
            }
            PreparedWork::Produce(_) | PreparedWork::Units => Err(Error::InvalidParameter(
                "image preparation requires production before recording",
            )),
        }
    }

    fn needs_production(&self) -> bool {
        matches!(self.work, PreparedWork::Produce(_) | PreparedWork::Units)
    }

    fn resolve_resident_inputs(self, context: &Context) -> Self {
        // Unit work discovers storage when lowered. Only a prebuilt upload plan
        // needs to be rebuilt; if that plan cannot be prepared, keep the original.
        if matches!(self.work, PreparedWork::Produce(_))
            && let Ok(plan) = context.prepare_image(self.evaluation.clone())
        {
            return plan;
        }
        self
    }

    fn produce(self, worker: &Worker<'_>, layout: ImageLayout) -> Result<Arc<ImageValue>, Error> {
        let plan = match self.work {
            PreparedWork::Cached(image) => return Ok(image.image),
            PreparedWork::Gpu(plan) | PreparedWork::Produce(plan) => plan,
            PreparedWork::Units => {
                return worker.materialize_image(
                    &self.evaluation,
                    layout,
                    &mut WorkCounts::default(),
                );
            }
        };
        worker.working.admit_gpu(worker.context.device())?;
        let pixels = output_buffer(worker.context, layout.region)?;
        let mut counts = Production {
            worker: *worker,
            layout,
            pixels: &pixels,
        }
        .deliver(&mut worker.executor(), plan)?;
        Ok(counts.produced(ImageValue::new(pixels)))
    }
}

fn output_buffer(context: &Context, region: CellRegion) -> Result<wgpu::Buffer, Error> {
    Ok(context.device.try_create_buffer(&wgpu::BufferDescriptor {
        label: Some("prepared image result"),
        size: u64::from(region.width) * u64::from(region.height) * 16,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })?)
}

impl Context {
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
        Ok(RecordedImage::ready(self, buffer.into()))
    }

    /// Use a previously produced buffer-backed image without recording another evaluation.
    pub fn adopt_ready_image(&self, image: Image<ImageLayout>) -> Result<RecordedImage, Error> {
        if image.descriptor.format != ImageFormat::Rgba32Float {
            return Err(Error::InvalidParameter(
                "drawable image requires float RGBA storage",
            ));
        }
        RecordedImage::from_produced(self, image)
    }

    /// Record a drawable result using resident arguments without starting worker production.
    /// A request needing acquisition or CPU work is rejected; arguments are local to the recording.
    pub fn record_image(
        &self,
        mut evaluation: Evaluation,
        supplied: Vec<SuppliedImage>,
    ) -> Result<RecordedImage, Error> {
        evaluation.job = evaluation.job.with_supplied(supplied.into());
        self.prepare_image(evaluation)?.record(self)
    }

    /// Resolve a batch in request order. Resident images with compiled programs
    /// can be submitted on the first poll. Dropping the future withdraws demand.
    pub async fn request_images(
        &self,
        queue: &antitone_gpu::submission::Queue,
        evaluations: Vec<Evaluation>,
    ) -> Result<Vec<GpuImage>, Error> {
        let batch = self.prepare_batch(evaluations, false).await?;
        self.deliver_batch(queue, batch).await
    }

    /// Request a draw from resident inputs only. Compilation can still be pending;
    /// a batch requiring any image production is a miss, not a partial submission.
    pub async fn request_resident_images(
        &self,
        queue: &antitone_gpu::submission::Queue,
        evaluations: Vec<Evaluation>,
    ) -> Result<Option<Vec<GpuImage>>, Error> {
        let batch = self.prepare_batch(evaluations, true).await?;
        if !batch.iter().all(|(plan, _)| plan.can_record()) {
            return Ok(None);
        }
        self.deliver_batch(queue, batch).await.map(Some)
    }

    async fn deliver_batch(
        &self,
        queue: &antitone_gpu::submission::Queue,
        batch: Batch,
    ) -> Result<Vec<GpuImage>, Error> {
        let (plans, attachments): (Vec<_>, Vec<_>) = batch.into_iter().unzip();
        let images = if plans.iter().all(Preparation::can_record) {
            self.record_batch(plans)?
        } else {
            let images = self.produce_images(queue, plans)?;
            futures_util::future::try_join_all(images)
                .await
                .map_err(|error| (*error).clone())?
                .into_iter()
                .map(|image| RecordedImage::from_produced(self, image))
                .collect::<Result<Vec<_>, _>>()?
        };
        images
            .into_iter()
            .zip(attachments)
            .map(|(image, attachment)| image.deliver(queue, attachment))
            .collect()
    }

    async fn prepare_batch(
        &self,
        evaluations: Vec<Evaluation>,
        resident_only: bool,
    ) -> Result<Batch, Error> {
        let probe = self.prepare_draw(
            evaluations.iter().cloned(),
            resident_only,
            Compilation::Cached,
            || false,
        );
        let plans = match probe {
            Ok(plans) if plans.iter().all(|(plan, _)| plan.can_record()) => return Ok(plans),
            Ok(plans) => Some(plans),
            Err(error) if Compilation::required(&error) => None,
            Err(error) => return Err(error),
        };

        // A speculative first poll must be discardable without dispatching a
        // worker or reserving space for missing images.
        let mut first = true;
        std::future::poll_fn(|cx| {
            if std::mem::take(&mut first) {
                cx.waker().wake_by_ref();
                std::task::Poll::Pending
            } else {
                std::task::Poll::Ready(())
            }
        })
        .await;
        if let Some(plans) = plans {
            return Ok(plans);
        }
        let context = self.clone();
        worker::run(move |stop, _| {
            context.prepare_draw(evaluations, resident_only, Compilation::Allow, || {
                stop.is_cancelled()
            })
        })
        .await
        .map_err(|_| Error::Gpu("image planning worker panicked".into()))?
    }

    fn record_batch(&self, plans: Vec<Preparation>) -> Result<Vec<RecordedImage>, Error> {
        plans
            .into_iter()
            .map(|plan| plan.record_compiled(self))
            .collect()
    }

    fn prepare_draw(
        &self,
        evaluations: impl IntoIterator<Item = Evaluation>,
        resident_only: bool,
        compilation: Compilation,
        cancelled: impl Fn() -> bool,
    ) -> Result<Batch, Error> {
        let mut plans = Vec::new();
        for evaluation in evaluations {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            plans.push(self.prepare_using(evaluation, compilation)?);
        }
        // Missing inputs can change the eventual bindings. Leave compilation to
        // production in that case, without recording a resident subset.
        let resident = plans.iter().all(Preparation::can_record);
        plans
            .into_iter()
            .map(|plan| {
                if cancelled() {
                    return Err(Error::Cancelled);
                }
                if resident {
                    plan.resolve_programs(self, compilation)?;
                } else if resident_only {
                    return Ok((plan, None));
                }
                let attachment = self.attachment(&plan.evaluation, compilation)?;
                Ok((plan, attachment))
            })
            .collect()
    }

    /// Resolve an image inline on an existing blocking worker; never queue child work.
    pub fn request_image_on_worker(
        &self,
        evaluation: Evaluation,
        queue: &antitone_gpu::submission::Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<GpuImage, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let plan = self.prepare_image(evaluation)?;
        let attachment = self.attachment(&plan.evaluation, Compilation::Allow)?;
        let image = if plan.can_record() {
            plan.record(self)?
        } else {
            let image = self.produce_prepared(queue, plan, &cancelled)?;
            RecordedImage::from_produced(self, image)?
        };
        if cancelled() {
            return Err(Error::Cancelled);
        }
        image.deliver(queue, attachment)
    }

    #[cfg(test)]
    pub(crate) fn produce_image_on_worker(
        &self,
        evaluation: Evaluation,
        queue: &antitone_gpu::submission::Queue,
    ) -> Result<RecordedImage, Error> {
        let image = self.produce_prepared(queue, self.prepare_image(evaluation)?, || false)?;
        RecordedImage::from_produced(self, image)
    }

    fn prepared_layout(&self, evaluation: &Evaluation) -> Result<ImageLayout, Error> {
        let layout = ImageLayout {
            domain: evaluation.job.image().domain(),
            region: evaluation.job.region(),
            format: ImageFormat::Rgba32Float,
            backing: ImageBacking::Buffer,
        };
        let limits = self.device.limits();
        if layout.bytes() > limits.max_buffer_size
            || layout.bytes() > limits.max_storage_buffer_binding_size
        {
            return Err(Error::EvaluationLimit("prepared image exceeds GPU storage"));
        }
        Ok(layout)
    }

    pub(in crate::evaluation) fn prepare_image(
        &self,
        evaluation: Evaluation,
    ) -> Result<Preparation, Error> {
        self.prepare_using(evaluation, Compilation::Allow)
    }

    fn prepare_using(
        &self,
        evaluation: Evaluation,
        compilation: Compilation,
    ) -> Result<Preparation, Error> {
        let evaluation = evaluation.with_materializations(self.materializations());
        let root = evaluation.job.image();
        let region = evaluation.job.region();
        let layout = self.prepared_layout(&evaluation)?;
        let limits = self.device.limits();
        let cached = root.output(region)?.identity().and_then(|key| {
            self.products
                .ready::<ImageLayout>(key)
                .into_iter()
                .find(|image| *image.descriptor == layout)
        });
        let work = if let Some(image) = cached {
            self.products.used(&image.image);
            self.products.publish(&image, evaluation.retain);
            PreparedWork::Cached(image)
        } else {
            match evaluation.job.plan_image(region, compilation) {
                Ok(plan) if !plan.requires_production(root)? => {
                    match Executor::admit(&limits, &plan) {
                        Ok(()) => {
                            let missing =
                                plan.tiles.iter().flat_map(|tile| &tile.fragment.work).any(
                                    |work| {
                                        matches!(work, Work::Produce { .. } | Work::Upload { .. })
                                    },
                                );
                            if missing {
                                PreparedWork::Produce(plan)
                            } else {
                                PreparedWork::Gpu(plan)
                            }
                        }
                        Err(Error::EvaluationLimit(_)) => PreparedWork::Units,
                        Err(error) => return Err(error),
                    }
                }
                Ok(_) | Err(Error::EvaluationLimit(_)) => PreparedWork::Units,
                Err(error) => return Err(error),
            }
        };
        Ok(Preparation::new(evaluation, work))
    }

    /// Fulfil a captured preparation on an existing blocking worker, without queueing child work.
    /// This submits and waits; presentation callbacks must use recording or async production.
    pub(in crate::evaluation) fn produce_prepared(
        &self,
        queue: &antitone_gpu::submission::Queue,
        preparation: Preparation,
        cancelled: impl Fn() -> bool,
    ) -> Result<Image<ImageLayout>, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let source = self.acquire_source(
            queue,
            preparation
                .needs_production()
                .then_some(&preparation.evaluation)
                .into_iter(),
            true,
            &cancelled,
        );
        self.produce_one(queue, preparation, source.is_some(), &cancelled, &|| {})
    }

    fn produce_one(
        &self,
        queue: &antitone_gpu::submission::Queue,
        preparation: Preparation,
        resident: bool,
        cancelled: &dyn Fn() -> bool,
        progress: &dyn Fn(),
    ) -> Result<Image<ImageLayout>, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let preparation = if resident {
            preparation.resolve_resident_inputs(self)
        } else {
            preparation
        };
        let evaluation = &preparation.evaluation;
        let definition = evaluation.job.image();
        let region = evaluation.job.region();
        let identity =
            definition
                .output(region)?
                .identity()
                .cloned()
                .ok_or(Error::InvalidParameter(
                    "prepared image requires captured content",
                ))?;
        let layout = ImageLayout {
            domain: definition.domain(),
            region,
            format: ImageFormat::Rgba32Float,
            backing: ImageBacking::Buffer,
        };
        let retain = evaluation.retain;
        let working = RunWorkingSet::default();
        let scope = self.materializations();
        let worker = Worker {
            context: self,
            queue,
            scope: &scope,
            working: &working,
            cancelled,
            progress,
        };
        let value = preparation.produce(&worker, layout)?;
        working.finish_gpu()?;
        let image = Image {
            identity,
            descriptor: Arc::new(layout),
            image: value,
        };
        scope.publish(&image, retain);
        Ok(image)
    }

    pub(in crate::evaluation) fn produce_images(
        &self,
        queue: &antitone_gpu::submission::Queue,
        prepared: Vec<Preparation>,
    ) -> Result<Vec<ImageFuture<ImageLayout>>, Error> {
        let scope = self.materializations();
        let mut requests = Vec::new();
        for preparation in &prepared {
            let evaluation = &preparation.evaluation;
            let value = evaluation.job.image();
            let region = evaluation.job.region();
            let identity =
                value
                    .output(region)?
                    .identity()
                    .cloned()
                    .ok_or(Error::InvalidParameter(
                        "prepared image requires captured content",
                    ))?;
            let layout = ImageLayout {
                domain: value.domain(),
                region,
                format: ImageFormat::Rgba32Float,
                backing: ImageBacking::Buffer,
            };
            requests.push((
                identity,
                Arc::new(layout),
                layout.bytes(),
                evaluation.request_policy(),
            ));
        }
        let (context, queue) = (self.clone(), queue.clone());
        let owned_scope = scope.clone();
        Ok(scope.obtain_many_for(requests, move |missing| async move {
            worker::run(move |stop, progress| {
                let working = RunWorkingSet::default();
                let cancelled = || stop.is_cancelled();
                let plans = prepared
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, plan)| missing.binary_search(&i).is_ok().then_some(plan))
                    .collect::<Vec<_>>();
                let source = context.acquire_source(
                    &queue,
                    plans
                        .iter()
                        .filter(|plan| plan.needs_production())
                        .map(|plan| &plan.evaluation),
                    true,
                    &cancelled,
                );
                if cancelled() {
                    return Err(Error::Cancelled);
                }

                let worker = Worker {
                    context: &context,
                    queue: &queue,
                    scope: &owned_scope,
                    working: &working,
                    cancelled: &cancelled,
                    progress,
                };
                // Interleave worker phases only when each root already needs
                // them. A second cache miss must not replace a compiled shader
                // with evaluation of its constituent phases.
                if plans.len() > 1
                    && plans
                        .iter()
                        .all(|plan| matches!(plan.work, PreparedWork::Units))
                {
                    let jobs = plans
                        .iter()
                        .map(|plan| {
                            let evaluation = plan.evaluation.clone();
                            let layout = ImageLayout {
                                domain: evaluation.job.image().domain(),
                                region: evaluation.job.region(),
                                format: ImageFormat::Rgba32Float,
                                backing: ImageBacking::Buffer,
                            };
                            (evaluation, layout)
                        })
                        .collect::<Vec<_>>();
                    let selected = jobs.iter().collect::<Vec<_>>();
                    if let Some(images) = worker.materialize_units_many(&selected)? {
                        working.finish_gpu()?;
                        return Ok(images);
                    }
                }
                let shared = if source.is_none() && plans.len() > 1 {
                    shared::acquire(&worker, &plans)?
                } else {
                    None
                };
                let produce = |plan, cancelled: &dyn Fn() -> bool| {
                    context
                        .produce_one(
                            &queue,
                            plan,
                            source.is_some() || shared.is_some(),
                            cancelled,
                            progress,
                        )
                        .map(|image| image.image)
                };
                // Overlap two independent traversals of a resident input without
                // multiplying upload work or spawning one worker per batch member.
                if let [a, b] = plans.as_slice()
                    && source.is_some()
                    && !batch_units::depends_on(a.evaluation.image(), b.evaluation.image())
                    && !batch_units::depends_on(b.evaluation.image(), a.evaluation.image())
                {
                    let [first, second] = plans.try_into().unwrap_or_else(|_| unreachable!());
                    return produce_pair(first, second, cancelled, produce);
                }
                plans
                    .into_iter()
                    .map(|plan| produce(plan, &cancelled))
                    .collect()
            })
            .await
            .map_err(|_| Error::Gpu("image preparation worker panicked".into()))?
        }))
    }
}

/// Either failure retires the sibling at its normal cancellation checkpoints.
/// Join both before dropping the shared input and report the initiating failure.
fn produce_pair<P: Send, T: Send>(
    first: P,
    second: P,
    cancelled: impl Fn() -> bool + Sync,
    produce: impl Fn(P, &dyn Fn() -> bool) -> Result<T, Error> + Sync,
) -> Result<Vec<T>, Error> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let failed = AtomicBool::new(false);
    let run = |plan| {
        produce(plan, &|| failed.load(Ordering::Relaxed) || cancelled())
            .inspect_err(|_| failed.store(true, Ordering::Relaxed))
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(|| run(second));
        let a = run(first);
        let b = other
            .join()
            .map_err(|_| Error::Gpu("image preparation worker panicked".into()))?;
        match (a, b) {
            (Err(Error::Cancelled), Err(error)) => Err(error),
            (a, b) => Ok(vec![a?, b?]),
        }
    })
}
