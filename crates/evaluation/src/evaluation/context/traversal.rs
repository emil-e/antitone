//! Bounded execution of a captured demand into a consumer-owned sink.
use super::*;
use std::collections::VecDeque;

#[cfg(test)]
mod tests;

/// A captured demand and its input leases, consumed one bounded region at a time in sink order.
pub struct Traversal<'a, C> {
    context: &'a Context,
    queue: &'a antitone_gpu::submission::Queue,
    evaluation: Demand,
    pub(super) executor: Executor,
    stop: Stop<C>,
    _source: Option<Image<ImageLayout>>,
}

/// Optional observations for one delivery. No planning objects escape the traversal.
#[derive(Default)]
pub struct BlockProbe<'a> {
    /// Counters for the delivery submission, not separate producer submissions.
    pub timestamps: Option<ComputeTimestamps<'a>>,
    pub input_layouts: Option<&'a mut InputLayoutChanges>,
}

/// Count runs of equal-sized input rectangles in traversal order. Inputs may
/// be direct uploads or deferred calculations supplied to the planned fragment.
#[derive(Default)]
pub struct InputLayoutChanges {
    previous: Option<[u32; 2]>,
    changes: u64,
}

impl InputLayoutChanges {
    pub fn count(&self) -> u64 {
        self.changes
    }

    fn observe(&mut self, plan: &Plan) {
        for work in plan.tiles.iter().flat_map(|tile| &tile.fragment.work) {
            let output = match work {
                Work::Upload { output, .. } | Work::Produce { output, .. } => output,
                _ => continue,
            };
            let size = output.size();
            if self.previous != Some(size) {
                self.changes += 1;
                self.previous = Some(size);
            }
        }
    }
}

/// Ordered row bands for a destination that assembles complete scanlines.
/// The evaluator chooses each block and can share work across neighbours.
pub struct Scanlines<'a, C> {
    run: Traversal<'a, C>,
    band_height: u32,
    windows: std::iter::Peekable<WorkUnits>,
    blocks: VecDeque<CellRegion>,
    shared: Option<SharedPlans>,
}

struct SharedPlans {
    deliveries: VecDeque<Plan>,
    reusable: Vec<Image<ImageLayout>>,
}

impl<C: Fn() -> Result<(), Error>> Scanlines<'_, C> {
    /// Maximum dimensions of one destination block.
    pub fn capacity(&self) -> [u32; 2] {
        self.run.evaluation.job.tiling().tile
    }

    /// All blocks in a band arrive before the following band starts.
    pub fn band_height(&self) -> u32 {
        self.band_height
    }

    pub fn next_region(&mut self) -> Option<CellRegion> {
        if let Some(&next) = self.blocks.front() {
            return Some(next);
        }
        let [w, h] = self.capacity();
        let window = self.windows.peek()?;
        Some(CellRegion::new(
            [window.x, window.y],
            [w.min(window.width), h.min(window.height)],
        ))
    }

    /// Consume exactly the next block. Failure retires the stream: a sink
    /// that has already encoded work must not be invoked again for that block.
    pub fn deliver<E, S>(
        &mut self,
        sink: Sink<E, S>,
        probe: BlockProbe<'_>,
    ) -> Result<WorkCounts, Error>
    where
        E: FnMut(&mut wgpu::CommandEncoder, CellRegion, &wgpu::Buffer) -> Result<(), Error>,
        S: FnMut(),
    {
        self.deliver_image(by_region(sink), probe)
    }

    pub(super) fn deliver_image<E, S>(
        &mut self,
        mut sink: Sink<E, S>,
        probe: BlockProbe<'_>,
    ) -> Result<WorkCounts, Error>
    where
        E: FnMut(&mut wgpu::CommandEncoder, PlannedImage, &wgpu::Buffer) -> Result<(), Error>,
        S: FnMut(),
    {
        self.next_block(probe.input_layouts, |run, plan, started| {
            run.submit(
                plan,
                started,
                Sink {
                    encode: &mut sink.encode,
                    submitted: &mut sink.submitted,
                },
                probe.timestamps,
            )
        })
    }

    pub(super) fn next_block(
        &mut self,
        mut layouts: Option<&mut InputLayoutChanges>,
        submit: impl FnMut(&mut Traversal<'_, C>, &Plan, &mut bool) -> Result<Option<WorkCounts>, Error>,
    ) -> Result<WorkCounts, Error> {
        self.run.stop.check()?;
        let mut total = WorkCounts::default();
        let first = if self.blocks.is_empty() {
            self.begin_window(&mut layouts, &mut total)
                .inspect_err(|error| self.run.stop.fail(error))?
        } else {
            None
        };
        let region = self.blocks.pop_front().expect("nonempty scanline window");
        let work = self
            .run
            .execute(region, first, &mut self.shared, layouts, submit)
            .inspect_err(|error| self.run.stop.fail(error))?;
        total.include(work);
        Ok(total)
    }

    fn begin_window(
        &mut self,
        layouts: &mut Option<&mut InputLayoutChanges>,
        counts: &mut WorkCounts,
    ) -> Result<Option<Plan>, Error> {
        use super::super::plan::coalescing::Window;

        let combined = self
            .windows
            .next()
            .ok_or(Error::InvalidParameter("scanline stream is complete"))?;
        self.blocks.extend(tiled_units(combined, self.capacity())?);
        let regions = self.blocks.make_contiguous();
        let run = &self.run;
        let job = &run.evaluation.job;
        if regions.len() < 2 || !job.consider_groups() {
            return Ok(None);
        }
        let mut reusable = Vec::new();
        let group = diagnostics::measure(diagnostics::Phase::Plan, || {
            job.plan_window(regions, combined, |value, region| {
                // These private bindings are visible only to the planner
                // until every producer has submitted successfully.
                let pixels = prepared::output_buffer(run.context, region).ok()?;
                diagnostics::work_buffer_created(pixels.size());
                counts.buffers_allocated(1);
                let buffer = BufferImage::recorded(value, region, pixels).ok()?;
                if value.reuse
                    && let BufferImage::Produced(image) = &buffer
                {
                    reusable.push(image.clone());
                }
                SuppliedImage::from_buffer(value.clone(), region, buffer).ok()
            })
        });

        let (producers, deliveries) = match group {
            Some(Window::Shared {
                producers,
                deliveries,
            }) => (producers, deliveries),
            Some(Window::Independent(plan)) => return Ok(Some(plan)),
            None => return Ok(None),
        };
        let worker = Worker {
            context: run.context,
            queue: run.queue,
            scope: &run.executor.materializations(),
            working: &run.executor.working,
            cancelled: &|| run.stop.requested(),
            progress: &|| {},
        };
        for (plan, output) in producers {
            if let Some(layouts) = layouts {
                layouts.observe(&plan);
            }
            let production = Production {
                worker,
                layout: output.layout(),
                pixels: output.pixels(),
            };
            let result = production.deliver(&mut worker.executor(), plan);
            run.stop.check()?;
            match result {
                Ok(mut work) => {
                    work.produced(output.image);
                    counts.include(work);
                }
                Err(Error::EvaluationLimit(_) | Error::GpuOutOfMemory(_)) => {
                    worker.working.finish_gpu()?;
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        self.shared = Some(SharedPlans {
            deliveries,
            reusable,
        });
        Ok(None)
    }
}

fn by_region<E, S>(
    mut sink: Sink<E, S>,
) -> Sink<impl FnMut(&mut wgpu::CommandEncoder, PlannedImage, &wgpu::Buffer) -> Result<(), Error>, S>
where
    E: FnMut(&mut wgpu::CommandEncoder, CellRegion, &wgpu::Buffer) -> Result<(), Error>,
{
    Sink {
        encode: move |encoder: &mut wgpu::CommandEncoder,
                      image: PlannedImage,
                      pixels: &wgpu::Buffer| {
            (sink.encode)(encoder, image.region, pixels)
        },
        submitted: sink.submitted,
    }
}

impl<C: Fn() -> Result<(), Error>> Traversal<'_, C> {
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn deliver<E, S>(
        &mut self,
        region: CellRegion,
        sink: Sink<E, S>,
        probe: BlockProbe<'_>,
    ) -> Result<WorkCounts, Error>
    where
        E: FnMut(&mut wgpu::CommandEncoder, CellRegion, &wgpu::Buffer) -> Result<(), Error>,
        S: FnMut(),
    {
        let mut sink = by_region(sink);
        self.execute(
            region,
            None,
            &mut None,
            probe.input_layouts,
            |run, plan, started| {
                run.submit(
                    plan,
                    started,
                    Sink {
                        encode: &mut sink.encode,
                        submitted: &mut sink.submitted,
                    },
                    probe.timestamps,
                )
            },
        )
    }

    /// Encode the consumer's private output in the image submission. Arm readback
    /// after submit, and return only after it is safe for the sink to consume.
    fn submit<E, S>(
        &mut self,
        plan: &Plan,
        started: &mut bool,
        mut sink: Sink<E, S>,
        timestamps: Option<ComputeTimestamps<'_>>,
    ) -> Result<Option<WorkCounts>, Error>
    where
        E: FnMut(&mut wgpu::CommandEncoder, PlannedImage, &wgpu::Buffer) -> Result<(), Error>,
        S: FnMut(),
    {
        self.context.run_sink(
            &mut self.executor,
            self.queue,
            plan,
            (&|| self.stop.requested(), &|| {}),
            Delivery {
                sink: Sink {
                    encode: |encoder: &mut wgpu::CommandEncoder,
                             image: PlannedImage,
                             pixels: &wgpu::Buffer| {
                        *started = true;
                        (sink.encode)(encoder, image, pixels)
                    },
                    submitted: &mut sink.submitted,
                },
                destination: None,
                timestamps,
            },
        )
    }

    fn execute(
        &mut self,
        region: CellRegion,
        first: Option<Plan>,
        shared_plans: &mut Option<SharedPlans>,
        layouts: Option<&mut InputLayoutChanges>,
        mut submit: impl FnMut(&mut Self, &Plan, &mut bool) -> Result<Option<WorkCounts>, Error>,
    ) -> Result<WorkCounts, Error> {
        self.stop.check()?;
        let job = &self.evaluation.job;
        if !job.region().contains_region(region)
            || region.width > job.tiling().tile[0]
            || region.height > job.tiling().tile[1]
        {
            return Err(Error::InvalidParameter(
                "invalid processing destination unit",
            ));
        }
        let mut total = WorkCounts::default();
        let mut prepared = first.or_else(|| shared_plans.as_mut()?.deliveries.pop_front());
        loop {
            let grouped = shared_plans.is_some();
            let plan = match prepared.take() {
                Some(plan) => plan,
                None => diagnostics::measure(diagnostics::Phase::Plan, || {
                    self.evaluation.job.probe(region)
                })?,
            };
            let mut started = false;
            let result = submit(self, &plan, &mut started);

            // Consumer scratch can still fail while the shared inputs are live.
            // Retry independently only before the sink has seen any effects.
            if grouped && !matches!(result, Ok(Some(_))) {
                *shared_plans = None;
                self.executor.release_group();
                self.stop.check()?;
                if !started
                    && matches!(
                        result,
                        Err(Error::GpuOutOfMemory(_) | Error::EvaluationLimit(_))
                    )
                {
                    // A submitted producer still owns its buffers even after
                    // the group is dropped. Reclaim them before allocating again.
                    drop(plan);
                    self.executor.working.finish_gpu()?;
                    self.stop.check()?;
                    continue;
                }
            }
            let Some(counts) = result? else {
                return Err(self.stop.failure().unwrap_or(Error::Cancelled));
            };
            if let Some(layouts) = layouts {
                layouts.observe(&plan);
            }
            total.include(counts);
            if shared_plans
                .as_ref()
                .is_some_and(|group| group.deliveries.is_empty())
            {
                // Don't pin the group's outputs in the optional cache until
                // all consumers have succeeded without a low-memory fallback.
                for image in shared_plans.take().unwrap().reusable {
                    self.executor.materializations().publish(&image, true);
                }
                self.executor.release_group();
            }
            return Ok(total);
        }
    }
}

/// A stopped traversal must not resume or lose the caller's interruption reason.
struct Stop<C> {
    check: C,
    failure: std::cell::RefCell<Option<Error>>,
}

impl<C: Fn() -> Result<(), Error>> Stop<C> {
    fn new(check: C) -> Self {
        Self {
            check,
            failure: Default::default(),
        }
    }

    fn check(&self) -> Result<(), Error> {
        self.requested();
        self.failure().map_or(Ok(()), Err)
    }

    fn requested(&self) -> bool {
        let mut failure = self.failure.borrow_mut();
        if failure.is_none() {
            *failure = (self.check)().err();
        }
        failure.is_some()
    }

    fn fail(&self, error: &Error) {
        self.failure
            .borrow_mut()
            .get_or_insert_with(|| error.clone());
    }

    fn failure(&self) -> Option<Error> {
        self.failure.borrow().clone()
    }
}

impl Context {
    /// Deliver the demand within the destination's row workspace. A window
    /// spans at most two neighbouring columns and two rows of ordinary blocks.
    pub fn scanlines<'a, C: Fn() -> Result<(), Error>>(
        &'a self,
        queue: &'a antitone_gpu::submission::Queue,
        demand: Demand,
        max_rows: u32,
        check: C,
    ) -> Result<Scanlines<'a, C>, Error> {
        let tiling = Tiling::for_stream(&demand, &self.device.limits(), max_rows)?;
        self.stream(
            queue,
            self.bind(demand).with_tiling(tiling),
            max_rows,
            check,
        )
    }

    pub(super) fn stream<'a, C: Fn() -> Result<(), Error>>(
        &'a self,
        queue: &'a antitone_gpu::submission::Queue,
        evaluation: Demand,
        max_rows: u32,
        check: C,
    ) -> Result<Scanlines<'a, C>, Error> {
        self.traversal(queue, evaluation, check)?.windows(max_rows)
    }
}

impl<'a, C: Fn() -> Result<(), Error>> Traversal<'a, C> {
    fn windows(self, max_rows: u32) -> Result<Scanlines<'a, C>, Error> {
        let bounds = self.evaluation.bounds();
        let [width, height] = self.evaluation.job.tiling().tile;
        let band_height = if height <= max_rows / 2 {
            height * 2
        } else {
            height
        }
        .min(bounds.height);
        let windows = tiled_units(bounds, [width.saturating_mul(2), band_height])?.peekable();
        Ok(Scanlines {
            run: self,
            band_height,
            windows,
            blocks: VecDeque::new(),
            shared: None,
        })
    }
}

impl<'a> Worker<'a> {
    pub(super) fn readback_stream(
        &self,
        evaluation: Demand,
    ) -> Result<Scanlines<'a, impl Fn() -> Result<(), Error> + use<'a>>, Error> {
        let cancelled = self.cancelled;
        let height = evaluation.job.tiling().tile[1];
        // Horizontal neighbours can share producers without changing row-major
        // host visitation. Nested reads borrow the parent's leases and progress.
        Traversal {
            context: self.context,
            queue: self.queue,
            evaluation,
            executor: self.executor(),
            stop: Stop::new(move || {
                if cancelled() {
                    Err(Error::Cancelled)
                } else {
                    Ok(())
                }
            }),
            _source: None,
        }
        .windows(height)
    }
}

impl Context {
    /// Independent execution at explicit boundaries for equivalence fixtures.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn test_traversal<'a, C: Fn() -> Result<(), Error>>(
        &'a self,
        queue: &'a antitone_gpu::submission::Queue,
        demand: Demand,
        tile: [u32; 2],
        check: C,
    ) -> Result<Traversal<'a, C>, Error> {
        if tile.contains(&0) {
            return Err(Error::InvalidParameter("empty delivery capacity"));
        }
        let evaluation = self.bind(demand).with_tiling(Tiling { tile });
        self.traversal(queue, evaluation, check)
    }

    /// Prepare a bounded traversal on the existing worker, without queueing child work.
    pub(super) fn traversal<'a, C: Fn() -> Result<(), Error>>(
        &'a self,
        queue: &'a antitone_gpu::submission::Queue,
        evaluation: Demand,
        check: C,
    ) -> Result<Traversal<'a, C>, Error> {
        let stop = Stop::new(check);
        stop.check()?;
        // A single delivery has no neighbouring blocks to amortize a full
        // upload. Let its own admission and bounded input reads run first.
        let [w, h] = evaluation.job.tiling().tile;
        let bounds = evaluation.bounds();
        let source = if bounds.width > w || bounds.height > h {
            self.acquire_source(queue, std::iter::once(&evaluation), false, &|| {
                stop.requested()
            })
        } else {
            None
        };
        if let Some(error) = stop.failure() {
            return Err(error);
        }
        Ok(Traversal {
            context: self,
            queue,
            evaluation,
            executor: self.executor(),
            stop,
            _source: source,
        })
    }
}
