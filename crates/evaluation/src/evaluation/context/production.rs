//! Worker execution capabilities, separate from the image definition and optional retention.
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct Worker<'a> {
    pub context: &'a Context,
    pub queue: &'a antitone_gpu::submission::Queue,
    pub scope: &'a Materializations,
    pub working: &'a RunWorkingSet,
    pub cancelled: &'a dyn Fn() -> bool,
    pub progress: &'a dyn Fn(),
}

pub(crate) struct Production<'a> {
    pub worker: Worker<'a>,
    pub layout: ImageLayout,
    pub pixels: &'a wgpu::Buffer,
}
impl<'a> std::ops::Deref for Production<'a> {
    type Target = Worker<'a>;
    fn deref(&self) -> &Worker<'a> {
        &self.worker
    }
}

pub(super) fn admitted_plans<'a>(
    evaluation: Demand,
    region: CellRegion,
    budget: Tiling,
    limits: wgpu::Limits,
    (cancelled, progress): (&'a dyn Fn() -> bool, &'a dyn Fn()),
) -> Result<impl Iterator<Item = Result<Plan, Error>> + 'a, Error> {
    Ok(tiled_units(region, budget.tile)?.map(move |region| {
        progress();
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let plan = evaluation.job.probe(region)?;
        admit_plan(&evaluation, &plan, &limits)?;
        Ok(plan)
    }))
}

pub(super) fn admit_plan(
    evaluation: &Demand,
    plan: &Plan,
    limits: &wgpu::Limits,
) -> Result<(), Error> {
    if plan.requires_production(evaluation.job.image())? {
        super::super::unit::plan_with_limits(
            evaluation.job.image(),
            plan.region,
            evaluation.job.tiling(),
            Some(limits),
        )?
        .admit_for(limits)?;
    }
    Executor::admit(limits, plan)
}

impl Production<'_> {
    pub(crate) fn produce(&self, evaluation: &Demand) -> Result<WorkCounts, Error> {
        let evaluation = evaluation.clone().with_materializations(self.scope.clone());
        let node = evaluation.job.image();
        let tiling = evaluation.job.tiling();
        if let Some(counts) = self.copy_ready(node)? {
            return Ok(counts);
        }
        if node
            .source()
            .is_some_and(|source| source.acquisition_tile().is_some())
        {
            return self.produce_units(node, tiling);
        }
        let stored = super::super::materialized::Stored::find(
            Some(self.scope),
            &[],
            node,
            self.layout.region,
        )?
        .is_some();
        if !stored
            && super::super::unit::can_inline(
                node,
                self.layout.region,
                tiling,
                Some(&self.context.device().limits()),
            )?
        {
            let plan = evaluation.job.probe(self.layout.region)?;
            let deferred = plan.requires_production(node)?
                || Executor::admit(&self.context.device().limits(), &plan).is_err();
            return if deferred {
                self.produce_units(node, tiling)
            } else {
                self.deliver(&mut self.executor(), plan)
            };
        }
        if !stored
            && matches!(
                super::super::unit::lowering(
                    node,
                    self.layout.region,
                    tiling,
                    Some(&self.context.device().limits())
                )?,
                super::super::unit::Lowering::Deferred
            )
        {
            return self.produce_units(node, tiling);
        }
        self.evaluate(&evaluation)
    }

    pub(super) fn evaluate(&self, evaluation: &Demand) -> Result<WorkCounts, Error> {
        let mut executor = self.executor();
        let mut stats = WorkCounts::default();
        for plan in admitted_plans(
            evaluation.clone(),
            self.layout.region,
            evaluation.job.tiling(),
            self.context.device().limits(),
            (self.cancelled, self.progress),
        )? {
            stats.include(self.deliver(&mut executor, plan?)?);
        }
        Ok(stats)
    }

    pub(in crate::evaluation) fn run_sink(
        &self,
        executor: &mut Executor,
        plan: &Plan,
        sink: impl FnMut(&mut wgpu::CommandEncoder, PlannedImage, &wgpu::Buffer) -> Result<(), Error>,
    ) -> Result<Option<WorkCounts>, Error> {
        self.context.run_sink(
            executor,
            self.queue,
            plan,
            (self.cancelled, self.progress),
            Delivery {
                destination: Some(self.pixels),
                ..Delivery::to_sink(Sink {
                    encode: sink,
                    submitted: || {},
                })
            },
        )
    }

    pub(in crate::evaluation) fn deliver(
        &self,
        executor: &mut Executor,
        plan: Plan,
    ) -> Result<WorkCounts, Error> {
        (self.progress)();
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        let resident = plan.recording_passes() <= Plan::MAX_RECORDING_PASSES
            && plan.region == self.layout.region
            && !plan
                .tiles
                .iter()
                .flat_map(|tile| &tile.fragment.work)
                .any(|work| matches!(work, Work::Upload { .. } | Work::Produce { .. }));
        if resident {
            let recorded = self.executor().prepare(self.context.device(), plan)?;
            let mut encoder = self
                .context
                .device()
                .create_command_encoder(&Default::default());
            let encoded =
                recorded.encode_result_owned(self.context.device(), &mut encoder, self.pixels)?;
            let mut stats = encoded.counts;
            stats.include(recorded.preparation.clone());
            let resources = encoded.resources;
            if (self.cancelled)() {
                return Err(Error::Cancelled);
            }
            self.working.submit_gpu(
                self.context.device(),
                self.queue,
                encoder,
                resources,
                || recorded.submitted(),
            )?;
            stats.submitted();
            Ok(stats)
        } else {
            let mut copied = 0;
            let mut stats = self
                .run_sink(executor, &plan, |encoder, part, input| {
                    copied += u64::from(part.cells()) * 16;
                    for row in 0..part.region.height {
                        let destination =
                            ((u64::from((part.region.y - self.layout.region.y) as u32)
                                + u64::from(row))
                                * u64::from(self.layout.region.width)
                                + u64::from((part.region.x - self.layout.region.x) as u32))
                                * 16;
                        encoder.copy_buffer_to_buffer(
                            input,
                            u64::from(row) * u64::from(part.region.width) * 16,
                            self.pixels,
                            destination,
                            u64::from(part.region.width) * 16,
                        );
                    }
                    Ok(())
                })?
                .ok_or(Error::Cancelled)?;
            stats.cost.add(Cost::copy(copied));
            Ok(stats)
        }
    }
}

impl Worker<'_> {
    pub(in crate::evaluation) fn submit_work(
        &self,
        plan: Plan,
        inputs: &[&wgpu::Buffer],
        images: &[Arc<ImageValue>],
    ) -> Result<WorkCounts, Error> {
        let recorded = self.executor().prepare(self.context.device(), plan)?;
        let mut encoder = self
            .context
            .device()
            .create_command_encoder(&Default::default());
        let mut encoded =
            recorded.encode_work_owned(self.context.device(), &mut encoder, inputs)?;
        for image in images {
            encoded.resources.image(image);
        }
        let mut stats = encoded.counts;
        stats.include(recorded.preparation.clone());
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        self.working.submit_gpu(
            self.context.device(),
            self.queue,
            encoder,
            encoded.resources,
            || recorded.submitted(),
        )?;
        stats.submitted();
        Ok(stats)
    }

    pub(in crate::evaluation) fn executor(&self) -> Executor {
        Executor::with_scope(self.context.programs.clone(), self.scope.clone())
            .with_working(self.working.clone())
    }

    fn produce_input_into(
        &self,
        image: &value::Value,
        output: PlannedImage,
        pixels: &wgpu::Buffer,
    ) -> Result<WorkCounts, Error> {
        if image.domain().grid != output.domain.grid {
            return Err(Error::InvalidParameter(
                "requested grid differs from composed image",
            ));
        }
        let evaluation = self.query(image.clone(), output.region)?;
        let mut counts = WorkCounts::default();
        if let Some((region, host)) = self.host_image(image, output.region, &mut counts)? {
            let values = host.as_host().expect("host image dependency");
            // Only the parent's submission flushes these writes and publishes the GPU result.
            for row in 0..output.region.height {
                if (self.cancelled)() {
                    return Err(Error::Cancelled);
                }
                let from = region.index([output.region.x, output.region.y + row as i32]);
                self.queue.write_buffer(
                    pixels,
                    u64::from(row) * u64::from(output.region.width) * 16,
                    bytemuck::cast_slice(&values[from..from + output.region.width as usize]),
                );
            }
            counts
                .cost
                .add(Cost::upload(u64::from(output.cells()) * 16));
            return Ok(counts);
        }
        Production {
            worker: *self,
            layout: ImageLayout {
                domain: output.domain,
                region: output.region,
                format: ImageFormat::Rgba32Float,
                backing: ImageBacking::Buffer,
            },
            pixels,
        }
        .produce(&evaluation)
    }
}

impl Context {
    /// Resolve the requested RGBA region into caller-owned scratch on the existing worker.
    /// Cancellation retires delivery; callers must discard any partial result.
    pub fn produce_into(
        &self,
        queue: &antitone_gpu::submission::Queue,
        evaluation: &Demand,
        pixels: &wgpu::Buffer,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<WorkCounts>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let evaluation = &self.bind(evaluation.clone());
        let layout = ImageLayout {
            domain: evaluation.image().domain(),
            region: evaluation.bounds(),
            format: ImageFormat::Rgba32Float,
            backing: ImageBacking::Buffer,
        };
        if pixels.size() < super::unit::rgba_bytes(layout.region)?
            || !pixels
                .usage()
                .contains(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST)
        {
            return Err(Error::InvalidParameter(
                "production destination cannot hold the requested pixels",
            ));
        }
        let working = RunWorkingSet::default();
        let producer = Production {
            worker: Worker {
                context: self,
                queue,
                scope: &self.materializations(),
                working: &working,
                cancelled: &cancelled,
                progress: &|| {},
            },
            layout,
            pixels,
        };
        match producer.produce(evaluation) {
            Ok(counts) => {
                working.finish_gpu()?;
                Ok((!cancelled()).then_some(counts))
            }
            Err(Error::Cancelled) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(in crate::evaluation) fn run_sink<E, S>(
        &self,
        executor: &mut Executor,
        queue: &antitone_gpu::submission::Queue,
        plan: &Plan,
        (cancelled, progress): (&dyn Fn() -> bool, &dyn Fn()),
        delivery: Delivery<'_, E, S>,
    ) -> Result<Option<WorkCounts>, Error>
    where
        E: FnMut(&mut wgpu::CommandEncoder, PlannedImage, &wgpu::Buffer) -> Result<(), Error>,
        S: FnMut(),
    {
        let scope = executor.materializations();
        let working = executor.working.clone();
        let worker = Worker {
            context: self,
            queue,
            scope: &scope,
            working: &working,
            cancelled,
            progress,
        };
        let result = executor.run_produced_sink(
            self.device(),
            queue,
            plan,
            cancelled,
            delivery,
            (
                |image, layout, counts| worker.direct_gpu_input(image, layout, counts),
                |image, output, pixels| worker.produce_input_into(image, output, pixels),
            ),
        );
        match result {
            Err(Error::Cancelled) if cancelled() => Ok(None),
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Candidate {
        invalid: bool,
        described: Arc<Mutex<Vec<CellRegion>>>,
    }
    impl Operation for Candidate {
        fn key(&self) -> Option<RetainedKey> {
            Some(RetainedKey::new(("admission candidate", self.invalid)))
        }
        fn calculation(
            self: Arc<Self>,
            _: &[Value],
            domain: Domain,
            region: CellRegion,
            _: Tiling,
        ) -> Result<Option<value::Calculation>, Error> {
            self.described.lock().unwrap().push(region);
            if self.invalid {
                return Err(Error::InvalidParameter(
                    "evaluation resource exceeds GPU limits",
                ));
            }
            value::Calculation::new(
                domain,
                region,
                vec![],
                value::Operation::new(
                    "constant candidate",
                    (),
                    "fn pixel(p:vec2i,at:vec2f)->vec4f{return vec4f(2.,-1.,0.25,0.);}",
                    "pixel",
                    value::Access::Pointwise,
                ),
            )
            .map(Some)
        }
    }

    #[test]
    fn normal_traversal_rejects_device_and_semantic_failures_without_shape_search() {
        let (device, _) = crate::evaluation::test_device();
        let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
        let region: CellRegion = [0, 0, 8, 4].into();
        let domain = Domain {
            bounds: Some(region),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        };
        let budget = Tiling { tile: [8, 4] };
        let limits = wgpu::Limits {
            max_buffer_size: 128,
            max_storage_buffer_binding_size: 128,
            ..device.limits()
        };
        for invalid in [false, true] {
            let described = Arc::new(Mutex::new(Vec::new()));
            let root = Value::from_operation(
                domain,
                [],
                Candidate {
                    invalid,
                    described: described.clone(),
                },
            );
            let evaluation = context
                .request(
                    root,
                    Region {
                        bounds: region,
                        grid: domain.grid,
                    },
                    budget,
                )
                .unwrap();
            let plans = admitted_plans(
                evaluation,
                region,
                budget,
                limits.clone(),
                (&|| false, &|| {}),
            )
            .unwrap()
            .collect::<Result<Vec<_>, _>>();
            let seen = described.lock().unwrap();
            assert!(!seen.is_empty());
            if invalid {
                assert!(matches!(
                    plans,
                    Err(Error::InvalidParameter(
                        "evaluation resource exceeds GPU limits"
                    ))
                ));
                assert!(
                    seen.iter().all(|r| *r == region),
                    "semantic failure was subdivided: {seen:?}"
                );
            } else {
                assert!(matches!(
                    plans,
                    Err(Error::EvaluationLimit(
                        "evaluation output exceeds GPU limits"
                    ))
                ));
                assert!(
                    seen.iter().all(|r| *r == region),
                    "device rejection does not cause shape search"
                );
            }
        }
    }
}
