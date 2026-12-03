use super::*;
mod admission;
mod nested;
use std::sync::Mutex;

struct Clear {
    domain: Domain,
    region: CellRegion,
}
impl GpuKernel for Clear {
    fn lower(&self, f: &mut Fragment, slots: &[Resource]) -> Result<PlannedImage, Error> {
        f.compute(
            "@group(0) @binding(0) var<storage,read_write> total: array<vec4f>;\n\
            @compute @workgroup_size(64) fn clear(@builtin(global_invocation_id) id:vec3u) {\
            if id.x < arrayLength(&total) { total[id.x] = vec4f(0.0); }}",
            "clear",
            vec![(0, Binding::Write(slots[0]))],
            self.region.width * self.region.height,
        );
        Ok(PlannedImage {
            domain: self.domain,
            region: self.region,
            resource: slots[0],
        })
    }
}
struct Add {
    domain: Domain,
    region: CellRegion,
    weight: f32,
}
impl GpuKernel for Add {
    fn lower(&self, f: &mut Fragment, slots: &[Resource]) -> Result<PlannedImage, Error> {
        let weight = f.uniform(&[self.weight, 0., 0., 0.]);
        f.compute(
            "@group(0) @binding(0) var<storage,read> input: array<vec4f>;\n\
            @group(0) @binding(1) var<storage,read_write> total: array<vec4f>;\n\
            @group(0) @binding(2) var<uniform> weight: vec4f;\n\
            @compute @workgroup_size(64) fn add(@builtin(global_invocation_id) id:vec3u) {\
            if id.x < arrayLength(&total) { total[id.x] += input[id.x] * weight.x; }}",
            "add",
            vec![
                (0, Binding::Read(slots[0])),
                (1, Binding::Write(slots[1])),
                (2, weight),
            ],
            self.region.width * self.region.height,
        );
        Ok(PlannedImage {
            domain: self.domain,
            region: self.region,
            resource: slots[1],
        })
    }
}
struct Finish {
    domain: Domain,
    region: CellRegion,
}
impl GpuKernel for Finish {
    fn lower(&self, f: &mut Fragment, slots: &[Resource]) -> Result<PlannedImage, Error> {
        f.compute(
            "@group(0) @binding(0) var<storage,read> total: array<vec4f>;\n\
            @group(0) @binding(1) var<storage,read_write> output: array<vec4f>;\n\
            @compute @workgroup_size(64) fn finish(@builtin(global_invocation_id) id:vec3u) {\
            if id.x < arrayLength(&output) { output[id.x] = total[id.x]; }}",
            "finish",
            vec![(0, Binding::Read(slots[0])), (1, Binding::Write(slots[1]))],
            self.region.width * self.region.height,
        );
        Ok(PlannedImage {
            domain: self.domain,
            region: self.region,
            resource: slots[1],
        })
    }
}

struct Ramp(Arc<Mutex<Vec<CellRegion>>>);
impl Source for Ramp {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([0, 0, 1000, 20].into()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        self.0.lock().unwrap().push(region);
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| [x as f32, y as f32, 0., 0.]))
            .collect())
    }
}

fn sum_unit(inputs: Vec<Value>, domain: Domain, region: CellRegion) -> WorkUnit {
    let phases = vec![
        GpuPhase {
            reads: vec![],
            inputs: vec![UnitValue::State(0)],
            kernel: Arc::new(Clear { domain, region }),
        },
        GpuPhase {
            reads: vec![Read::new(0, region)],
            inputs: vec![UnitValue::Read(0), UnitValue::State(0)],
            kernel: Arc::new(Add {
                domain,
                region,
                weight: 1.,
            }),
        },
        GpuPhase {
            reads: vec![Read::new(
                0,
                CellRegion::new([400, 10], [region.width, region.height]),
            )],
            inputs: vec![UnitValue::Read(0), UnitValue::State(0)],
            kernel: Arc::new(Add {
                domain,
                region,
                weight: 2.,
            }),
        },
        GpuPhase {
            reads: vec![],
            inputs: vec![UnitValue::State(0), UnitValue::Output],
            kernel: Arc::new(Finish { domain, region }),
        },
    ];

    WorkUnit {
        inputs,
        domain,
        output: region,
        work: UnitWork::Gpu(GpuUnit {
            state: vec![u64::from(region.width) * u64::from(region.height) * 16],
            phases: Box::new(phases.into_iter().map(Ok)),
        }),
    }
}

#[test]
fn cancellation_after_a_contribution_prevents_final_output_writes_and_more_source_reads() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use wgpu::util::DeviceExt;

    struct ObserveContribution(Arc<dyn GpuKernel>, Arc<AtomicBool>);
    impl GpuKernel for ObserveContribution {
        fn lower(
            &self,
            fragment: &mut Fragment,
            slots: &[Resource],
        ) -> Result<PlannedImage, Error> {
            let image = self.0.lower(fragment, slots)?;
            self.1.store(true, Ordering::SeqCst);
            Ok(image)
        }
    }

    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(Mutex::new(Vec::new()));
    let input = source(Arc::new(Ramp(reads.clone())));
    let domain = input.domain();
    let region = CellRegion::new([0, 0], [4, 1]);
    let unit = sum_unit(vec![input], domain, region)
        .admit_for(&device.limits())
        .unwrap();
    let UnitWork::Gpu(mut work) = unit.work else {
        panic!("expected a phased GPU fixture");
    };
    let armed = Arc::new(AtomicBool::new(false));
    let observe = armed.clone();
    work.phases = Box::new(work.phases.enumerate().map(move |(i, phase)| {
        phase.map(|mut phase| {
            if i == 1 {
                assert_eq!(phase.reads, [Read::new(0, region)]);
                assert!(!phase.inputs.contains(&UnitValue::Output));
                phase.kernel = Arc::new(ObserveContribution(phase.kernel, observe.clone()));
            }
            phase
        })
    }));
    assert!(reads.lock().unwrap().is_empty());

    let pixels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("cancelled unit output sentinel"),
        contents: bytemuck::cast_slice(&[[1234f32; 4]; 4]),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let stopped = Arc::new(AtomicBool::new(false));
    let (stop, accumulating) = (stopped.clone(), armed.clone());
    let _observation = queue.observe_submissions(move || {
        if accumulating.load(Ordering::SeqCst) {
            stop.store(true, Ordering::SeqCst);
        }
    });
    let scope = context.test_materializations(false);
    let working = RunWorkingSet::default();
    let worker = Worker {
        context: &context,
        queue: &queue,
        scope: &scope,
        working: &working,
        cancelled: &|| stopped.load(Ordering::SeqCst),
        progress: &|| {},
    };
    assert!(matches!(
        worker.gpu_unit(unit.inputs, region, work, &pixels),
        Err(Error::Cancelled)
    ));
    assert!(armed.load(Ordering::SeqCst) && stopped.load(Ordering::SeqCst));
    assert_eq!(*reads.lock().unwrap(), [region]);
    assert_eq!(read_buffer(&device, &queue, &pixels), [[1234.; 4]; 4]);
}

#[test]
fn declared_gpu_phases_keep_accumulator_state_across_disconnected_upstream_reads() {
    let (device, queue) = crate::evaluation::test_device();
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
    let region = CellRegion::new([0, 0], [4, 1]);
    let reads = Arc::new(Mutex::new(Vec::new()));
    let input = source(Arc::new(Ramp(reads.clone())));
    let domain = Domain {
        bounds: Some(region),
        ..input.domain()
    };
    let unit = sum_unit(vec![input], domain, region)
        .admit_for(&device.limits())
        .unwrap();
    assert!(reads.lock().unwrap().is_empty());
    let UnitWork::Gpu(work) = unit.work else {
        unreachable!()
    };
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("accumulator output"),
        size: 64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    worker.gpu_unit(unit.inputs, region, work, &output).unwrap();
    let pixels = crate::evaluation::execute::read(&device, &queue, &output);
    assert_eq!(
        pixels,
        vec![
            [800., 20., 0., 0.],
            [803., 20., 0., 0.],
            [806., 20., 0., 0.],
            [809., 20., 0., 0.]
        ]
    );
    let reads = reads.lock().unwrap();
    assert!(reads.iter().any(|r| r.contains_region(region)));
    assert!(
        reads
            .iter()
            .any(|r| r.contains_region([400, 10, 4, 1].into()))
    );
}
struct ObservedRamp {
    scope: Materializations,
    working: RunWorkingSet,
    reads: Arc<Mutex<Vec<CellRegion>>>,
    retention: bool,
}
impl Source for ObservedRamp {
    fn domain(&self) -> Domain {
        Ramp(Arc::new(Mutex::new(Vec::new()))).domain()
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("round-owned batch ramp"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        if region.x == 400 && !self.retention {
            let value = source(Arc::new(Self {
                scope: self.scope.clone(),
                working: self.working.clone(),
                reads: self.reads.clone(),
                retention: self.retention,
            }));
            assert!(
                self.scope
                    .ready::<ImageLayout>(value.identity().unwrap())
                    .iter()
                    .all(|image| image.descriptor.region.x != 0
                        || self.working.submitted_owns(&image.image)),
                "previous-round inputs without optional retention must be owned by submitted GPU work"
            );
        }
        self.reads.lock().unwrap().push(region);
        Ramp(Arc::new(Mutex::new(Vec::new()))).read(region)
    }
}

#[test]
fn related_declared_units_share_containing_reads_and_release_them_after_completion() {
    let (device, queue) = crate::evaluation::test_device();
    for generated_bytes in [0, 1 << 20] {
        let context = Context::new(&device, CachePolicy { generated_bytes });
        let scope = context.materializations();
        scope.set_retention_enabled(true);
        let reads = Arc::new(Mutex::new(Vec::new()));
        let working = RunWorkingSet::default();
        let input = source(Arc::new(ObservedRamp {
            scope: scope.clone(),
            working: working.clone(),
            reads: reads.clone(),
            retention: generated_bytes != 0,
        }));
        // Narrow first: sharing must follow read geometry, not the caller's root order.
        let evaluations = [2, 4]
            .map(|width| {
                let region = CellRegion::new([0, 0], [width, 1]);
                let domain = Domain { bounds: Some(region), ..input.domain() };
                let remote = CellRegion::new([400,10],[width,1]);
                let root = Value::new(domain, region,
                    vec![input.request(region).unwrap(), input.request(remote).unwrap()],
                    value::Operation::new("disconnected sum", (), "fn pixel(p:vec2i,at:vec2f)->vec4f { return input_0(p)+2.0*input_1(p+vec2i(400,10)); }", "pixel", value::Access::Neighborhood)
                ).unwrap();
                context
                    .request(
                        root.clone(),
                        Region {
                            bounds: region,
                            grid: root.domain().grid,
                        },
                        Tiling { tile: [4, 1] },
                    )
                    .unwrap()
            })
            .to_vec();
        let worker = Worker {
            context: &context,
            queue: &queue,
            scope: &scope,
            working: &working,
            cancelled: &|| false,
            progress: &|| {},
        };
        let mut total = 0;
        let targets = evaluations
            .iter()
            .map(|evaluation| {
                let region = evaluation.region().bounds;
                let domain = evaluation.job.image().domain();
                let unit = sum_unit(vec![input.clone()], domain, region)
                    .admit_for(&device.limits())
                    .unwrap();
                total += u64::from(region.width) * u64::from(region.height) * 32;
                Target {
                    evaluation,
                    layout: ImageLayout {
                        domain,
                        region,
                        format: ImageFormat::Rgba32Float,
                        backing: ImageBacking::Buffer,
                    },
                    unit: Some(unit),
                }
            })
            .collect();
        let images = worker.materialize_targets(targets).unwrap().unwrap();
        working.finish_gpu().unwrap();
        for (image, width) in images.iter().zip([2, 4]) {
            let expected = (0..width)
                .map(|x| [800. + 3. * x as f32, 20., 0., 0.])
                .collect::<Vec<_>>();
            assert_eq!(
                crate::evaluation::execute::read(&device, &queue, image.as_buffer().unwrap()),
                expected
            );
        }
        assert_eq!(
            *reads.lock().unwrap(),
            vec![
                CellRegion::new([0, 0], [4, 1]),
                CellRegion::new([400, 10], [4, 1])
            ],
            "one source traversal per round, independently of optional retention"
        );
        assert_eq!(
            scope
                .ready::<ImageLayout>(input.identity().unwrap())
                .is_empty(),
            generated_bytes == 0,
            "phase inputs use the same optional budget as other materializations"
        );
        if generated_bytes == 0 {
            assert_eq!(context.retained_bytes(), 0);
        } else {
            assert!(
                context.retained_bytes() > 0,
                "selected root outputs must actually use optional retention in the positive-cache arm"
            );
        }
        scope.set_retention_enabled(false);
        assert!(
            scope
                .ready::<ImageLayout>(input.identity().unwrap())
                .is_empty(),
            "completed roots do not hide phase-input owners outside optional retention"
        );
    }
}
