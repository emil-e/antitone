//! Persistent GPU state and phase-local ordinary image ownership.
use super::*;
use antitone_gpu::allocation::DeviceAllocationExt;

pub(super) struct GpuExecution {
    inputs: Vec<value::Value>,
    states: Vec<wgpu::Buffer>,
    output: wgpu::Buffer,
    pub(super) phases: Box<dyn Iterator<Item = Result<GpuPhase, Error>> + Send>,
    has_output: bool,
}
impl GpuExecution {
    pub(super) fn new(
        worker: &Worker<'_>,
        inputs: Vec<value::Value>,
        _region: CellRegion,
        work: GpuUnit,
        output: &wgpu::Buffer,
        counts: &mut WorkCounts,
    ) -> Result<Self, Error> {
        let limits = worker.context.device().limits();
        worker.working.admit_gpu(worker.context.device())?;
        let states = work
            .state
            .into_iter()
            .map(|size| {
                if size == 0
                    || size % 4 != 0
                    || size > limits.max_buffer_size
                    || size > limits.max_storage_buffer_binding_size
                {
                    return Err(Error::InvalidParameter(
                        "unit state exceeds GPU storage limits",
                    ));
                }
                let buffer = worker
                    .context
                    .device()
                    .try_create_buffer(&wgpu::BufferDescriptor {
                        label: Some("calculation unit state"),
                        size,
                        usage: wgpu::BufferUsages::STORAGE
                            | wgpu::BufferUsages::COPY_SRC
                            | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                    .map_err(Error::from)?;
                diagnostics::work_buffer_created(size);
                Ok(buffer)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        counts.buffers_allocated(states.len());
        Ok(Self {
            inputs,
            states,
            output: output.clone(),
            phases: work.phases,
            has_output: false,
        })
    }

    pub(super) fn execute(
        &mut self,
        worker: &Worker<'_>,
        phase: GpuPhase,
        reads_owner: &mut Vec<Arc<ImageValue>>,
        counts: &mut WorkCounts,
    ) -> Result<(), Error> {
        (worker.progress)();
        if (worker.cancelled)() {
            return Err(Error::Cancelled);
        }
        self.has_output |= phase.inputs.contains(&UnitValue::Output);
        let limits = worker.context.device().limits();
        let mut reads = Vec::with_capacity(phase.reads.len());
        let mut captures = Vec::<(value::Value, CellRegion, Arc<ImageValue>)>::new();
        for read in phase.reads {
            read.region.validate()?;
            let upstream = self
                .inputs
                .get(read.input)
                .filter(|input| input.domain().contains_region(read.region))
                .ok_or(Error::InvalidParameter("unit read exceeds upstream image"))?;
            let layout = ImageLayout {
                domain: upstream.domain(),
                region: read.region,
                format: ImageFormat::Rgba32Float,
                backing: ImageBacking::Buffer,
            };
            let bytes = layout.bytes();
            if bytes > limits.max_buffer_size || bytes > limits.max_storage_buffer_binding_size {
                return Err(Error::InvalidParameter(
                    "phase read exceeds GPU storage limits",
                ));
            }
            if let Some((_, _, image)) = captures
                .iter()
                .find(|(input, region, _)| input.same_capture(upstream) && *region == read.region)
            {
                reads.push(image.clone());
                continue;
            }
            let output = upstream.output(read.region)?;
            let ready = output.identity().and_then(|identity| {
                worker
                    .scope
                    .ready::<ImageLayout>(identity)
                    .into_iter()
                    .find(|image| *image.descriptor == layout)
            });
            if let Some(image) = ready.as_ref().filter(|image| {
                reads_owner
                    .iter()
                    .any(|owner| Arc::ptr_eq(owner, &image.image))
            }) {
                super::super::materialized::validate(upstream.domain(), layout, &image.image)?;
                captures.push((upstream.clone(), read.region, image.image.clone()));
                reads.push(image.image.clone());
                continue;
            }
            let input = Worker { ..*worker };
            let query = input.query(upstream.clone(), read.region)?;
            let image = input.materialize_image(&query, layout, counts)?;
            // Fully tiled sources publish their acquisition units; this phase read
            // can instead be a transient assembly across several of them.
            if upstream
                .source()
                .is_none_or(|source| source.acquisition_tile().is_none())
                && let Some(identity) = output.identity()
            {
                worker.scope.submitted_image(&Image {
                    identity: identity.clone(),
                    descriptor: Arc::new(layout),
                    image: image.clone(),
                });
            }
            // Discovery remains in Materializations. These handles only keep this round's
            // shared reads alive until the last scheduled consumer has submitted.
            if !reads_owner.iter().any(|owner| Arc::ptr_eq(owner, &image)) {
                reads_owner.push(image.clone());
            }
            captures.push((upstream.clone(), read.region, image.clone()));
            reads.push(image);
        }
        let mut fragment = Fragment::with_programs(Some(worker.context.programs.clone()));
        let mut buffers = Vec::new();
        let mut slots = Vec::new();
        for (slot, value) in phase.inputs.into_iter().enumerate() {
            let (buffer, writable) = match value {
                UnitValue::Read(index) => (
                    reads
                        .get(index)
                        .and_then(|image| image.as_buffer())
                        .ok_or(Error::InvalidParameter("unknown GPU phase read"))?,
                    false,
                ),
                UnitValue::State(index) => (
                    self.states
                        .get(index)
                        .ok_or(Error::InvalidParameter("unknown unit state"))?,
                    true,
                ),
                UnitValue::Output => (&self.output, true),
            };
            slots.push(fragment.resource(Storage::Input {
                slot,
                bytes: buffer.size(),
                writable,
            }));
            buffers.push(buffer);
        }
        let result = phase.kernel.lower(&mut fragment, &slots)?;
        counts.include(worker.submit_work(Plan::from_work(fragment, result)?, &buffers, &reads)?);
        Ok(())
    }

    pub(super) fn finish(&self) -> Result<(), Error> {
        if !self.has_output {
            return Err(Error::InvalidParameter("GPU unit has no output phase"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Coordinates {
        domain: Domain,
        named: bool,
        cells: Arc<AtomicUsize>,
    }
    impl Source for Coordinates {
        fn domain(&self) -> Domain {
            self.domain
        }
        fn identity(&self) -> Option<RetainedKey> {
            self.named
                .then(|| RetainedKey::new(("phase alias coordinates", self.domain)))
        }
        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
            self.cells
                .fetch_add((region.width * region.height) as usize, Ordering::Relaxed);
            Ok((region.y..region.bottom())
                .flat_map(|y| {
                    (region.x..region.right())
                        .map(move |x| [(x + 2 * y) as f32, (y - 4) as f32, (x - y) as f32, 0.125])
                })
                .collect())
        }
    }

    #[test]
    fn repeated_named_and_anonymous_phase_reads_share_their_actual_captured_input() {
        let (device, queue) = crate::evaluation::test_device();
        let region = CellRegion::new([-2, 5], [4, 4]);
        let domain = Domain {
            bounds: Some(region),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        };
        for named in [false, true] {
            let cells = Arc::new(AtomicUsize::new(0));
            let source = source(Arc::new(Coordinates {
                domain,
                named,
                cells: cells.clone(),
            }))
            .request(region)
            .unwrap();
            let operands = vec![source.clone(), source];
            let sum = Value::new(domain, region, operands.clone(), value::Operation::new(
                "repeated source weighted sum", (),
                "fn pixel(p:vec2i,position:vec2f,a:vec4f,b:vec4f)->vec4f { return vec4f(a.rgb+2.0*b.rgb,a.w); }",
                "pixel", value::Access::Pointwise,
            )).unwrap();
            let UnitWork::Gpu(mut compiled) =
                sum.plan_unit(region, Tiling { tile: [4, 4] }).unwrap().work
            else {
                panic!("GPU fixture");
            };
            let kernel = compiled.phases.next().unwrap().unwrap().kernel;
            let unit = WorkUnit {
                inputs: operands,
                domain,
                output: region,
                work: UnitWork::Gpu(GpuUnit {
                    state: vec![],
                    phases: Box::new((0..2).map(move |_| {
                        Ok(GpuPhase {
                            reads: vec![Read::new(0, region), Read::new(1, region)],
                            inputs: vec![UnitValue::Read(0), UnitValue::Read(1), UnitValue::Output],
                            kernel: kernel.clone(),
                        })
                    })),
                }),
            }
            .admit_for(&device.limits())
            .unwrap();
            assert_eq!(cells.load(Ordering::Relaxed), 0);
            let UnitWork::Gpu(work) = unit.work else {
                unreachable!()
            };
            let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
            let scope = context.test_materializations(false);
            let working = RunWorkingSet::default();
            let worker = Worker {
                context: &context,
                queue: &queue,
                scope: &scope,
                working: &working,
                cancelled: &|| false,
                progress: &|| {},
            };
            let output = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("repeated phase result"),
                size: 4 * 4 * 16,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            worker.gpu_unit(unit.inputs, region, work, &output).unwrap();
            let pixels = crate::evaluation::execute::read(&device, &queue, &output);
            assert_eq!(pixels.len(), 16);
            for (i, pixel) in pixels.iter().enumerate() {
                let x = region.x + (i % region.width as usize) as i32;
                let y = region.y + (i / region.width as usize) as i32;
                assert_eq!(
                    *pixel,
                    [
                        (3 * (x + 2 * y)) as f32,
                        (3 * (y - 4)) as f32,
                        (3 * (x - y)) as f32,
                        0.125
                    ]
                );
            }
            let acquired = cells.load(Ordering::Relaxed);
            assert!(
                acquired > 0 && acquired <= 2 * pixels.len(),
                "at most one physical input per phase: named={named}, {acquired}"
            );
        }
    }
}
