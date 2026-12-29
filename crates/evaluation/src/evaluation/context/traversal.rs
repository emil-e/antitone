//! Bounded execution of a captured demand into a consumer-owned sink.
use super::*;

#[cfg(test)]
mod tests;

/// A captured demand and its input leases, consumed one bounded region at a time in sink order.
pub struct Traversal<'a, C> {
    context: &'a Context,
    queue: &'a antitone_gpu::submission::Queue,
    evaluation: Evaluation,
    executor: Executor,
    stop: Stop<C>,
    _source: Option<Image<ImageLayout>>,
}

/// Optional observations for one delivery. No planning objects escape the traversal.
#[derive(Default)]
pub struct BlockProbe<'a> {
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

impl<C: Fn() -> Result<(), Error>> Traversal<'_, C> {
    fn plan(&self, region: CellRegion) -> Result<Plan, Error> {
        let job = &self.evaluation.job;
        if !job.region().contains_region(region)
            || region.width > job.tiling().tile[0]
            || region.height > job.tiling().tile[1]
        {
            return Err(Error::InvalidParameter(
                "invalid processing destination unit",
            ));
        }
        job.probe(region)
    }

    /// Encode the consumer's private output in the image submission. Arm readback
    /// after submit, and return only after it is safe for the sink to consume.
    pub fn deliver<E, S>(
        &mut self,
        region: CellRegion,
        mut sink: Sink<E, S>,
        probe: BlockProbe<'_>,
    ) -> Result<WorkCounts, Error>
    where
        E: FnMut(&mut wgpu::CommandEncoder, CellRegion, &wgpu::Buffer) -> Result<(), Error>,
        S: FnMut(),
    {
        self.stop.check()?;
        let plan = diagnostics::measure(diagnostics::Phase::Plan, || self.plan(region))?;
        let counts = self.context.run_sink(
            &mut self.executor,
            self.queue,
            &plan,
            (&|| self.stop.requested(), &|| {}),
            Delivery {
                sink: Sink {
                    encode: |encoder: &mut wgpu::CommandEncoder,
                             image: PlannedImage,
                             pixels: &wgpu::Buffer| {
                        (sink.encode)(encoder, image.region, pixels)
                    },
                    submitted: sink.submitted,
                },
                destination: None,
                timestamps: probe.timestamps,
            },
        )?;
        let Some(counts) = counts else {
            return Err(self.stop.failure().unwrap_or(Error::Cancelled));
        };
        if let Some(layouts) = probe.input_layouts {
            layouts.observe(&plan);
        }
        Ok(counts)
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

    fn failure(&self) -> Option<Error> {
        self.failure.borrow().clone()
    }
}

impl Context {
    /// Prepare a bounded traversal on the existing worker, without queueing child work.
    pub fn traversal<'a, C: Fn() -> Result<(), Error>>(
        &'a self,
        queue: &'a antitone_gpu::submission::Queue,
        evaluation: Evaluation,
        check: C,
    ) -> Result<Traversal<'a, C>, Error> {
        let stop = Stop::new(check);
        stop.check()?;
        // A stream can reuse resident input without retaining each source it traverses.
        let source = self.acquire_source(queue, std::iter::once(&evaluation), false, &|| {
            stop.requested()
        });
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
