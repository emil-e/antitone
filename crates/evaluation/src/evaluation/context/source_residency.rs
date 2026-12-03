//! Select optional source storage for a complete evaluation demand, before tiled execution.
use super::*;
use std::sync::OnceLock;

#[cfg(test)]
mod tests;

/// An execution's input leases are independent of optional retention. Related
/// deliveries may run in stages without reacquiring their shared source.
#[derive(Clone)]
pub struct EvaluationRun {
    source: Arc<OnceLock<Option<Image<ImageLayout>>>>,
    retain_source: bool,
}

impl Default for EvaluationRun {
    fn default() -> Self {
        Self {
            source: Arc::default(),
            retain_source: true,
        }
    }
}

impl EvaluationRun {
    pub(super) fn prepare_sources(
        &self,
        context: &Context,
        queue: &antitone_gpu::submission::Queue,
        evaluation: &Evaluation,
        cancelled: &dyn Fn() -> bool,
    ) -> bool {
        self.source
            .get_or_init(|| {
                let root = evaluation.image();
                let mut sources = root.ancestors().filter(|value| value.source().is_some());
                let source = sources.next()?;
                // At most one full texture per run. Multiple independent sources
                // still use the ordinary bounded rectangle acquisition.
                if sources.any(|other| !other.same_definition(source)) {
                    return None;
                }
                let scope = context.materializations();
                let upload = context.resident_source_texture(
                    queue,
                    source,
                    |layout| {
                        let demand = evaluation.region();
                        admitted(layout, demand) && needs_source(&scope, root, demand.bounds)
                    },
                    self.retain_source,
                    cancelled,
                );
                match upload {
                    Ok(texture) => texture,
                    Err(Error::Cancelled) => None,
                    Err(error) => {
                        log::debug!(error = error.to_string().as_str(); "resident_source_unavailable");
                        None
                    }
                }
            })
            .is_some()
    }
}

fn admitted(source: ImageLayout, demand: Region) -> bool {
    // The projected demand is an upload heuristic, not a bound on declared reads.
    if source.domain.grid != Grid::axis_aligned([0.; 2], [1.; 2])
        || !(32 << 20..=768 << 20).contains(&source.bytes())
    {
        return false;
    }
    let Some(footprint) = clipped_footprint(demand, source.region) else {
        return false;
    };
    let cells = u64::from(source.region.width) * u64::from(source.region.height);
    footprint >= cells.div_ceil(2)
}

fn clipped_footprint(demand: Region, source: CellRegion) -> Option<u64> {
    let [x, y, width, height]: [u32; 4] = source.try_into().ok()?;
    let bounds = demand.bounds.validate().ok()?;
    let corners = [
        [bounds.x, bounds.y],
        [bounds.right(), bounds.y],
        [bounds.right(), bounds.bottom()],
        [bounds.x, bounds.bottom()],
    ]
    .map(|p| demand.grid.point(p.map(f64::from)));
    if corners.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let mut orientation = 0.;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        let c = corners[(i + 2) % 4];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross == 0. || (orientation != 0. && cross.signum() != orientation) {
            return None;
        }
        orientation = cross.signum();
    }

    let start = [x, y];
    let end = [x + width, y + height];
    let span = |axis| {
        let min = corners
            .iter()
            .map(|p| p[axis])
            .fold(f64::INFINITY, f64::min);
        let max = corners
            .iter()
            .map(|p| p[axis])
            .fold(f64::NEG_INFINITY, f64::max);
        // Keep the nearest real cell for constant boundary extension.
        let lo = min
            .floor()
            .clamp(f64::from(start[axis]), f64::from(end[axis] - 1)) as u32;
        let hi = max
            .ceil()
            .clamp(f64::from(start[axis] + 1), f64::from(end[axis])) as u32;
        u64::from(hi - lo)
    };
    Some(span(0) * span(1))
}

fn needs_source(scope: &Materializations, root: &Value, region: CellRegion) -> bool {
    // Admission is advisory. Follow declared reads, stopping at stored inputs.
    // Unavailable descriptions or a large probe can keep the ordinary plan.
    let mut pending = vec![(root, region)];
    for _ in 0..value::MAX_UNIT_VALUES {
        let Some((node, region)) = pending.pop() else {
            break;
        };
        match super::super::materialized::Stored::find(Some(scope), &[], node, region) {
            Ok(Some(_)) | Err(_) => continue,
            Ok(None) if node.source().is_some() => return true,
            Ok(None) => {}
        }
        if let Ok(reads) = node.operation().reads(region) {
            pending.extend(reads.into_iter().rev().filter_map(|read| {
                let input = node.inputs().get(read.input)?;
                Some((input, read.region))
            }));
        }
    }
    false
}

/// A captured demand and its input leases, consumed one bounded region at a time in sink order.
pub struct Traversal<'a, C> {
    context: &'a Context,
    queue: &'a antitone_gpu::submission::Queue,
    evaluation: Evaluation,
    executor: Executor,
    stop: Stop<C>,
    _run: EvaluationRun,
}

/// Optional observations for one delivery. No planning objects escape the traversal.
#[derive(Default)]
pub struct BlockProbe<'a> {
    pub timestamps: Option<ComputeTimestamps<'a>>,
    pub source_layouts: Option<&'a mut SourceLayoutChanges>,
}

/// Count transitions between planned source rectangle sizes across a traversal.
#[derive(Default)]
pub struct SourceLayoutChanges {
    previous: Option<[u32; 2]>,
    changes: u64,
}

impl SourceLayoutChanges {
    pub fn count(&self) -> u64 {
        self.changes
    }

    fn observe(&mut self, plan: &Plan) {
        for work in plan.tiles.iter().flat_map(|tile| &tile.fragment.work) {
            let output = match work {
                Work::Upload { output, .. } => output,
                Work::Produce { image, output } if image.source().is_some() => output,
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
        if let Some(layouts) = probe.source_layouts {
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
        let run = EvaluationRun {
            retain_source: false,
            ..Default::default()
        };
        run.prepare_sources(self, queue, &evaluation, &|| stop.requested());
        if let Some(error) = stop.failure() {
            return Err(error);
        }
        Ok(Traversal {
            context: self,
            queue,
            evaluation,
            executor: self.executor(),
            stop,
            _run: run,
        })
    }
}
