//! Evaluation demand and schedule declared resource lifetimes, without operation-specific dispatch.

use super::CellRegion as Rect;
use super::*;

pub(super) mod coalescing;
mod recording;
mod required;
mod sharing;
mod values;
use recording::Recording;
use required::productions_are_required;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Policy {
    #[default]
    Materialized,
    Composed,
}

/// Preferred traversal dimensions; operations may declare their own natural units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tiling {
    pub tile: [u32; 2],
}

impl Tiling {
    /// Amortize submissions without requiring unbounded readback or a wide
    /// gather in original coordinates. Pitch estimates span, not exact reads;
    /// each operation still declares and admits its actual dependencies.
    pub(super) fn for_stream(
        demand: &Demand,
        limits: &wgpu::Limits,
        max_rows: u32,
    ) -> Result<Self, Error> {
        let cells = (limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size)
            / 16)
            .min(512 * 512) as u32;
        if cells == 0 || max_rows == 0 {
            return Err(Error::EvaluationLimit("destination cannot hold one pixel"));
        }
        let bounds = demand.bounds();
        let [x, y] = demand
            .image()
            .domain()
            .grid
            .pitch
            .map(|pitch| (2560. / pitch.abs()).max(1.) as u32);
        let width = bounds.width.min(x).min(512).min(cells);
        let height = bounds.height.min(y).min(max_rows).min(cells / width);
        Ok(Self {
            tile: [width, height],
        })
    }

    pub(super) fn for_input(region: CellRegion) -> Self {
        // Input transfer chunks follow the demand, not the consumer's output tile.
        Self {
            tile: [region.width.min(512), region.height.min(128)],
        }
    }
}

pub struct Tile {
    pub fragment: Fragment,
    pub result: PlannedImage,
    pub slots: Vec<Storage>,
    pub assignment: Vec<usize>,
    pub last_use: Vec<usize>,
}

/// Captured demand. Physical planning is lazy and bounded by the traversal's lookahead.
#[derive(Clone)]
pub struct Job {
    root: value::Value,
    region: Rect,
    tiling: Tiling,
    policy: Policy,
    materializations: Option<Materializations>,
    supplied: Arc<[SuppliedImage]>,
    limits: Option<wgpu::Limits>,
}

impl Job {
    pub fn new(root: impl Into<value::Value>, region: Rect, tiling: Tiling) -> Result<Self, Error> {
        let root = root.into();
        region.validate()?;
        if tiling.tile.contains(&0) || !root.domain().contains_region(region) {
            return Err(Error::InvalidParameter("invalid evaluation job demand"));
        }

        Ok(Self {
            root,
            region,
            tiling,
            policy: Policy::Materialized,
            materializations: None,
            supplied: Arc::from([]),
            limits: None,
        })
    }

    pub(super) fn with_limits(mut self, limits: wgpu::Limits) -> Self {
        self.limits = Some(limits);
        self
    }

    pub(super) fn image(&self) -> &value::Value {
        &self.root
    }
    pub(super) fn materializations(&self) -> Option<&Materializations> {
        self.materializations.as_ref()
    }

    pub(super) fn with_tiling(mut self, tiling: Tiling) -> Self {
        self.tiling = tiling;
        self
    }

    pub(super) fn tiling(&self) -> Tiling {
        self.tiling
    }

    pub(super) fn region(&self) -> Rect {
        self.region
    }

    pub fn with_policy(mut self, policy: Policy) -> Self {
        self.policy = policy;
        self
    }

    pub(super) fn with_materializations(mut self, scope: Materializations) -> Self {
        self.materializations = Some(scope);
        self
    }

    pub(super) fn with_supplied(mut self, supplied: Arc<[SuppliedImage]>) -> Self {
        self.supplied = supplied;
        self
    }

    pub(super) fn probe(&self, region: Rect) -> Result<Plan, Error> {
        self.plan_image(region, Compilation::Allow)
    }

    pub(super) fn plan_image(&self, region: Rect, compilation: Compilation) -> Result<Plan, Error> {
        self.plan_region(region, compilation, |fragment, planning| {
            evaluate_region(&self.root, region, fragment, planning).map(Some)
        })?
        .ok_or(Error::InvalidParameter("image has no raster plan"))
    }

    fn plan_region(
        &self,
        region: Rect,
        compilation: Compilation,
        lower: impl Fn(&mut Recording, Planning<'_>) -> Result<Option<PlannedImage>, Error>,
    ) -> Result<Option<Plan>, Error> {
        let planning = Planning {
            compilation,
            policy: self.policy,
            programs: self
                .materializations
                .as_ref()
                .map(Materializations::programs),
            discover: self.materializations.is_some(),
            supplied: &self.supplied,
            tile: self.tiling.tile,
            limits: self.limits.as_ref(),
            shared: None,
        };
        if let Some(shared) = sharing::Reads::plan(&self.root, region, planning)? {
            let mut fragment = shared.recording.clone();
            let result = lower(
                &mut fragment,
                Planning {
                    shared: Some(&shared),
                    ..planning
                },
            )?;
            if let Some(result) = result
                && shared.consumed_by(&fragment.gpu)
            {
                return fragment.finish(result, self).map(Some);
            }
        }
        let mut fragment = Recording::new(planning.fragment());
        lower(&mut fragment, planning)?
            .map(|result| fragment.finish(result, self))
            .transpose()
    }

    pub(super) fn texture_plan(
        &self,
        texture: &wgpu::Texture,
        write: TextureWrite,
    ) -> Result<Plan, Error> {
        if texture.format() != wgpu::TextureFormat::Rgba32Float
            || texture.dimension() != wgpu::TextureDimension::D2
            || texture.depth_or_array_layers() != 1
            || texture.sample_count() != 1
            || !texture
                .usage()
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            || [texture.width(), texture.height()] != [self.region.width, self.region.height]
            || self.tiling.tile[0] < self.region.width
            || self.tiling.tile[1] < self.region.height
        {
            return Err(Error::InvalidParameter(
                "texture attachment differs from composed image",
            ));
        }
        self.plan_region(self.region, Compilation::Allow, |prefix, planning| {
            for callable in [true, false] {
                let mut fragment = prefix.clone();
                let sample = if callable {
                    sample_region(&self.root, self.region, &mut fragment, planning)
                } else {
                    evaluate_region(&self.root, self.region, &mut fragment, planning)
                        .map(|image| Sampled::raster(&mut fragment.gpu, image))
                };
                let Ok(sample) = sample else {
                    continue;
                };
                if productions_are_required(&self.root, self.region, &fragment.gpu.work, planning)
                    .unwrap_or(false)
                {
                    let output = PlannedImage {
                        domain: self.root.domain(),
                        region: self.region,
                        resource: fragment
                            .gpu
                            .resource(Storage::RenderTarget(texture.clone())),
                    };
                    sample.render(&mut fragment.gpu, output, write)?;
                    if planning.fits(&fragment.gpu, output)? {
                        *prefix = fragment;
                        return Ok(Some(output));
                    }
                }
            }
            Ok(None)
        })?
        .ok_or(Error::InvalidParameter(
            "image cannot be recorded into the texture attachment",
        ))
    }

    pub fn plans(&self) -> impl Iterator<Item = Result<Plan, Error>> + '_ {
        tiled_units(self.region, self.tiling.tile)
            .expect("job validates its region and tile size")
            .map(|region| self.probe(region))
    }
}

pub struct Plan {
    pub domain: Domain,
    pub region: Rect,
    pub tiles: Vec<Tile>,
}

impl Plan {
    // wgpu-core creates raw pass-body and pre-pass command buffers. Keep caller
    // recordings small; larger programs execute in phases on workers.
    pub(super) const MAX_RECORDING_PASSES: usize = 32;

    pub(super) fn recording_passes(&self) -> usize {
        self.tiles
            .iter()
            .flat_map(|tile| &tile.fragment.work)
            .filter(|work| matches!(work, Work::Compute { .. } | Work::Render { .. }))
            .count()
    }

    /// Largest declared slot set, not a native allocation or complete live-memory peak.
    pub(crate) fn scheduled_bytes(&self) -> u64 {
        self.tiles
            .iter()
            .map(|tile| tile.slots.iter().map(Storage::bytes).sum())
            .max()
            .unwrap_or(0)
    }

    pub(super) fn requires_production(&self, root: &value::Value) -> Result<bool, Error> {
        for work in self.tiles.iter().flat_map(|tile| &tile.fragment.work) {
            if let Work::Produce { image, output } = work
                && image.domain() == root.domain()
                && root.domain().contains_region(output.region)
                && image
                    .output(output.region)?
                    .same_value(&root.output(output.region)?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn from_work(fragment: Fragment, result: PlannedImage) -> Result<Self, Error> {
        result.region.validate()?;
        if !result.domain.contains_region(result.region) {
            return Err(Error::InvalidParameter(
                "work result outside declared domain",
            ));
        }

        let domain = result.domain;
        let region = result.region;
        let tile = schedule(fragment, result)?;
        Ok(Self {
            domain,
            region,
            tiles: vec![tile],
        })
    }

    #[cfg(test)]
    pub fn new(root: impl Into<value::Value>, region: Rect, tiling: Tiling) -> Result<Self, Error> {
        Self::with_policy(root, region, tiling, Policy::Materialized)
    }

    #[cfg(test)]
    pub fn with_policy(
        root: impl Into<value::Value>,
        region: Rect,
        tiling: Tiling,
        policy: Policy,
    ) -> Result<Self, Error> {
        let job = Job::new(root, region, tiling)?.with_policy(policy);
        let mut tiles = Vec::new();
        for plan in job.plans() {
            tiles.extend(plan?.tiles);
        }
        Ok(Self {
            domain: job.root.domain(),
            region,
            tiles,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Planning<'a> {
    compilation: Compilation,
    pub policy: Policy,
    programs: Option<&'a Arc<Programs>>,
    discover: bool,
    pub supplied: &'a [SuppliedImage],
    pub tile: [u32; 2],
    pub limits: Option<&'a wgpu::Limits>,
    shared: Option<&'a sharing::Reads>,
}

impl Planning<'_> {
    fn fragment(self) -> Fragment {
        let mut fragment = Fragment::with_programs(self.programs.cloned());
        fragment.compilation = self.compilation;
        fragment
    }

    fn operand(self) -> Recording {
        let fragment = self.fragment();
        Recording::new(match self.shared {
            Some(shared) => shared.arguments(fragment),
            None => fragment,
        })
    }

    fn fits(self, fragment: &Fragment, result: PlannedImage) -> Result<bool, Error> {
        // wgpu opens separate raw command buffers for pass bodies and barriers.
        // Large multi-pass programs stay phased on workers, not in caller encoders.
        if fragment
            .work
            .iter()
            .filter(|work| matches!(work, Work::Compute { .. } | Work::Render { .. }))
            .take(Plan::MAX_RECORDING_PASSES + 1)
            .count()
            > Plan::MAX_RECORDING_PASSES
        {
            return Ok(false);
        }

        let tile = schedule(fragment.clone(), result)?;
        let baseline = wgpu::Limits::default();
        if !tile
            .fragment
            .work
            .iter()
            .all(|work| bindings_fit(work, self.limits.unwrap_or(&baseline)))
        {
            return Ok(false);
        }
        Ok(self.limits.is_none_or(|limits| {
            tile.slots.iter().all(|storage| match storage {
                Storage::Buffer(bytes) => {
                    *bytes <= limits.max_buffer_size
                        && *bytes <= limits.max_storage_buffer_binding_size
                }
                Storage::Image { layout, .. } => {
                    layout.bytes() <= limits.max_buffer_size
                        && layout.bytes() <= limits.max_storage_buffer_binding_size
                }
                Storage::Texture(size) => {
                    size.iter().all(|v| *v <= limits.max_texture_dimension_2d)
                }
                _ => true,
            })
        }))
    }
}

fn bindings_fit(work: &Work, limits: &wgpu::Limits) -> bool {
    let bindings = match work {
        Work::Compute { bindings, .. } | Work::Render { bindings, .. } => bindings,
        _ => return true,
    };
    let mut counts = [0u32; 5];
    for (_, binding) in bindings {
        let kind = match binding {
            Binding::Shared(Shared::Buffer(buffer))
                if buffer.usage().contains(wgpu::BufferUsages::UNIFORM) =>
            {
                1
            }
            Binding::Read(_)
            | Binding::Write(_)
            | Binding::Shared(Shared::Buffer(_) | Shared::Image { view: None, .. }) => 0,
            Binding::Uniform(_) => 1,
            Binding::Texture(_)
            | Binding::Shared(Shared::Texture(_) | Shared::Image { view: Some(_), .. }) => 2,
            Binding::Shared(Shared::StorageTexture(_)) => 3,
            Binding::Shared(Shared::Sampler(_)) => 4,
        };
        counts[kind] += 1;
    }
    counts
        .into_iter()
        .zip([
            limits.max_storage_buffers_per_shader_stage,
            limits.max_uniform_buffers_per_shader_stage,
            limits.max_sampled_textures_per_shader_stage,
            limits.max_storage_textures_per_shader_stage,
            limits.max_samplers_per_shader_stage,
        ])
        .all(|(used, maximum)| used <= maximum)
}

fn check_raster_addressing(region: Rect) -> Result<(), Error> {
    if region.width.checked_mul(region.height).is_none() {
        return Err(Error::InvalidParameter(
            "evaluation raster exceeds GPU cell addressing",
        ));
    }
    Ok(())
}

fn evaluate_region(
    node: &value::Value,
    region: Rect,
    fragment: &mut Recording,
    planning: Planning<'_>,
) -> Result<PlannedImage, Error> {
    check_raster_addressing(region)?;
    if !node.domain().contains_region(region) {
        return Err(Error::InvalidParameter(
            "evaluation dependency outside declared domain",
        ));
    }

    if let Some(image) = planning.shared.and_then(|shared| shared.get(node, region)) {
        if image.region == region {
            return Ok(image);
        }
        let output = fragment.gpu.image(node.domain(), region);
        Sampled::raster(&mut fragment.gpu, image).materialize(&mut fragment.gpu, output)?;
        return Ok(output);
    }
    if !planning.supplied.is_empty()
        && let Some(stored) = Stored::find(None, planning.supplied, node, region)?
    {
        let output = node.output(region)?;
        if let Some(storage) = stored.buffer_storage(region, output.identity()) {
            return Ok(PlannedImage {
                domain: node.domain(),
                region,
                resource: fragment.gpu.resource(storage),
            });
        }
        let output = value::image_resource(
            &mut fragment.gpu,
            node,
            region,
            planning.discover && node.source().is_none(),
        );
        stored
            .sample(&mut fragment.gpu)
            .materialize(&mut fragment.gpu, output)?;
        return Ok(output);
    }

    let start = fragment.gpu.work.len();
    let result = lower_region(node, region, fragment, planning)?;
    fragment.boundary(node, start, result);
    Ok(result)
}

fn lower_region(
    node: &Value,
    region: Rect,
    fragment: &mut Recording,
    planning: Planning<'_>,
) -> Result<PlannedImage, Error> {
    let policy = planning.policy;
    let checkpoint = fragment.checkpoint();
    let original = node.request(region)?;
    let reuse = planning.discover && original.reuse;
    let tiling = Tiling {
        tile: planning.tile,
    };
    if !unit::single_unit(node, region, tiling)? {
        let output = value::image_resource(&mut fragment.gpu, &original, region, reuse);
        fragment.gpu.work.push(Work::Produce {
            image: original,
            output,
        });
        return Ok(output);
    }
    let calculation = match unit::calculation_with_limits(node, region, tiling, planning.limits) {
        Ok(calculation) => calculation,
        Err(Error::EvaluationLimit(_)) => {
            let output = value::image_resource(&mut fragment.gpu, &original, region, reuse);
            fragment.gpu.work.push(Work::Produce {
                image: original,
                output,
            });
            return Ok(output);
        }
        Err(error) => return Err(error),
    };
    let node = calculation.clone();
    let discover = reuse || (planning.discover && value::pixel_materialization(&node));

    if policy == Policy::Composed
        && let Some(graph) = value::FunctionGraph::new(&node)?
        && graph.may_fuse(planning.limits)
    {
        let sample = emit_graph(graph, fragment, planning)?;
        if productions_are_required(
            &original,
            region,
            &fragment.gpu.work[checkpoint.work..],
            planning,
        )? {
            let output = value::image_resource(&mut fragment.gpu, &original, region, discover);
            sample.materialize(&mut fragment.gpu, output)?;
            if planning.fits(&fragment.gpu, output)? {
                return Ok(output);
            }
        }
        fragment.rollback(checkpoint);
    }

    let recorded = values::record(&original, &node, region, fragment, planning)?;
    if let Some(output) = recorded {
        if productions_are_required(
            &original,
            region,
            &fragment.gpu.work[checkpoint.work..],
            planning,
        )? && planning.fits(&fragment.gpu, output)?
        {
            return Ok(output);
        }
        fragment.rollback(checkpoint);
        let output = value::image_resource(&mut fragment.gpu, &original, region, reuse);
        fragment.gpu.work.push(Work::Produce {
            image: original,
            output,
        });
        return Ok(output);
    }

    let lowering = super::unit::lowered(calculation, region, tiling, planning.limits)?;
    if matches!(lowering, super::unit::Lowering::Deferred) {
        let output = value::image_resource(&mut fragment.gpu, &original, region, discover);
        fragment.gpu.work.push(Work::Produce {
            image: original,
            output,
        });
        return Ok(output);
    }
    if let super::unit::Lowering::Source(source) = lowering {
        let output = value::image_resource(&mut fragment.gpu, &original, region, discover);
        fragment.gpu.work.push(Work::Upload { source, output });
        return Ok(output);
    }

    if policy == Policy::Composed
        && !value::is_copy(&node)
        && value::sampler(&node)
            .is_some_and(|producer| matches!(producer.access(), Access::Callable))
    {
        // This call is already materializing the result; only its own inputs
        // need to consider whether to stop fusion at a reusable boundary.
        let sample = sample_unstored_region(&original, region, fragment, planning)?;
        let output = value::image_resource(&mut fragment.gpu, &original, region, discover);
        sample.materialize(&mut fragment.gpu, output)?;
        if productions_are_required(
            &original,
            region,
            &fragment.gpu.work[checkpoint.work..],
            planning,
        )? && planning.fits(&fragment.gpu, output)?
        {
            return Ok(output);
        }
        fragment.rollback(checkpoint);
    }

    let super::unit::Lowering::Gpu {
        phase,
        inputs: operands,
    } = lowering
    else {
        return Err(Error::InvalidParameter("GPU stage has no phase"));
    };
    let inputs = phase
        .reads
        .into_iter()
        .map(|read| {
            let upstream = operands
                .get(read.input)
                .ok_or(Error::InvalidParameter("read references an unknown input"))?;
            evaluate_region(upstream, read.region, fragment, planning)
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let output = value::image_resource(&mut fragment.gpu, &original, region, discover);
    let slots = phase
        .inputs
        .iter()
        .map(|binding| match binding {
            UnitValue::Read(index) => inputs
                .get(*index)
                .map(|input| input.resource)
                .ok_or(Error::InvalidParameter("unknown phase read")),
            UnitValue::Output => Ok(output.resource),
            UnitValue::State(_) => Err(Error::InvalidParameter("unit state was not deferred")),
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let result = phase.kernel.lower(&mut fragment.gpu, &slots)?;
    if result != output {
        return Err(Error::InvalidParameter(
            "GPU phase changed its result layout",
        ));
    }
    if !productions_are_required(
        &original,
        region,
        &fragment.gpu.work[checkpoint.work..],
        planning,
    )? || !planning.fits(&fragment.gpu, output)?
    {
        fragment.rollback(checkpoint);
        let output = value::image_resource(&mut fragment.gpu, &original, region, discover);
        fragment.gpu.work.push(Work::Produce {
            image: original,
            output,
        });
        return Ok(output);
    }
    Ok(output)
}

fn emit_graph(
    graph: value::FunctionGraph,
    fragment: &mut Recording,
    planning: Planning<'_>,
) -> Result<Sampled, Error> {
    let input = graph
        .input
        .as_ref()
        .map(|(value, region)| sample_region(value, *region, fragment, planning))
        .transpose()?;
    graph.emit(&mut fragment.gpu, input)
}

fn sample_region(
    node: &value::Value,
    region: Rect,
    fragment: &mut Recording,
    planning: Planning<'_>,
) -> Result<Sampled, Error> {
    if !node.domain().contains_region(region) {
        return Err(Error::InvalidParameter(
            "sample demand outside declared domain",
        ));
    }
    if let Some(image) = planning.shared.and_then(|shared| shared.get(node, region)) {
        return Ok(Sampled::raster(&mut fragment.gpu, image));
    }
    if !planning.supplied.is_empty()
        && let Some(stored) = Stored::find(None, planning.supplied, node, region)?
    {
        return Ok(stored.sample(&mut fragment.gpu));
    }
    // Even partial explicit arguments establish a raster boundary. The
    // store may complete their coverage, but cannot create that boundary.
    if node.reuse || planning.supplied.iter().any(|image| image.supplies(node)) {
        let image = evaluate_region(node, region, fragment, planning)?;
        return Ok(Sampled::raster(&mut fragment.gpu, image));
    }
    sample_unstored_region(node, region, fragment, planning)
}

fn sample_unstored_region(
    node: &value::Value,
    region: Rect,
    fragment: &mut Recording,
    planning: Planning<'_>,
) -> Result<Sampled, Error> {
    let policy = planning.policy;
    let tiling = Tiling {
        tile: planning.tile,
    };
    if !unit::single_unit(node, region, tiling)? {
        check_raster_addressing(region)?;
        let image = node.request(region)?;
        // The worker assembles the exact read. Retain it as an ordinary image
        // in composed evaluation, so warm readers needn't assemble it again.
        let discover = policy == Policy::Composed && planning.discover && node.source().is_none();
        let output = value::image_resource(&mut fragment.gpu, &image, region, discover);
        fragment.gpu.work.push(Work::Produce { image, output });
        fragment.boundary(node, fragment.gpu.work.len() - 1, output);
        return Ok(Sampled::raster(&mut fragment.gpu, output));
    }
    let original = node;
    let calculation = match unit::calculation_with_limits(node, region, tiling, planning.limits) {
        Ok(calculation) => calculation,
        Err(Error::EvaluationLimit(_)) => {
            let input = evaluate_region(original, region, fragment, planning)?;
            return Ok(Sampled::raster(&mut fragment.gpu, input));
        }
        Err(error) => return Err(error),
    };
    if let Some(alias) = calculation.value()
        && !alias.same_capture(original)
    {
        return sample_region(alias, region, fragment, planning);
    }
    let node = &calculation;
    if policy == Policy::Composed
        && let Some(graph) = value::FunctionGraph::new(node)?
        && graph.may_fuse(planning.limits)
    {
        return emit_graph(graph, fragment, planning);
    }
    if let Some(producer) = value::sampler(node) {
        let inputs = producer
            .reads(region)?
            .into_iter()
            .map(|read| {
                let upstream = node
                    .input_value(read.input)
                    .ok_or(Error::InvalidParameter("read references an unknown input"))?;
                let demand = read.region;
                Ok(match producer.read_access(read.input) {
                    Access::Raster => {
                        SampleInput::Raster(evaluate_region(upstream, demand, fragment, planning)?)
                    }
                    Access::Callable if policy == Policy::Composed => {
                        SampleInput::Callable(sample_region(upstream, demand, fragment, planning)?)
                    }
                    Access::Callable => {
                        let image = evaluate_region(upstream, demand, fragment, planning)?;
                        SampleInput::Callable(Sampled::raster(&mut fragment.gpu, image))
                    }
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        producer.emit(&mut fragment.gpu, inputs, node.domain(), region)
    } else {
        let input = evaluate_region(original, region, fragment, planning)?;
        Ok(Sampled::raster(&mut fragment.gpu, input))
    }
}

pub(super) fn schedule(mut fragment: Fragment, mut result: PlannedImage) -> Result<Tile, Error> {
    // These dependencies refer to immutable calculations, not this command buffer's temporaries.
    // Fulfil them before encoding, so no unit waits for an unsubmitted parent encoder.
    fragment
        .work
        .sort_by_key(|work| !matches!(work, Work::Produce { .. }));
    if matches!(
        fragment.resources[result.resource.0],
        Storage::ResidentBuffer(_)
            | Storage::Image {
                pixels: Some(_),
                ..
            }
    ) {
        let output = fragment.image(result.domain, result.region);
        Sampled::raster(&mut fragment, result).materialize(&mut fragment, output)?;
        result = output;
    }
    if let Storage::Image {
        layout,
        pixels: None,
        ..
    } = &fragment.resources[result.resource.0]
    {
        fragment.resources[result.resource.0] = Storage::Buffer(layout.bytes());
    }
    let end = fragment.work.len();
    let mut initialized = fragment
        .resources
        .iter()
        .map(Storage::starts_initialized)
        .collect::<Vec<_>>();
    for work in &fragment.work {
        let bindings = match work {
            Work::Produce { output, .. } => {
                initialized[output.resource.0] = true;
                continue;
            }
            Work::Upload { output, .. } => {
                initialized[output.resource.0] = true;
                continue;
            }
            Work::Copy { source, target, .. } => {
                if !initialized[source.0] {
                    return Err(Error::InvalidParameter(
                        "fragment copies an uninitialized resource",
                    ));
                }
                if fragment.resources[target.0].read_only() {
                    return Err(Error::InvalidParameter(
                        "fragment copies into a read-only resource",
                    ));
                }
                initialized[target.0] = true;
                continue;
            }
            Work::Compute { bindings, .. } | Work::Render { bindings, .. } => bindings,
        };
        for (_, binding) in bindings {
            if let Binding::Read(r) | Binding::Texture(r) | Binding::Uniform(r) = binding
                && !initialized[r.0]
            {
                return Err(Error::InvalidParameter(
                    "fragment reads an uninitialized resource",
                ));
            }
        }
        for (_, binding) in bindings {
            if let Binding::Write(r) = binding {
                if fragment.resources[r.0].read_only() {
                    return Err(Error::InvalidParameter(
                        "fragment writes a read-only resident input",
                    ));
                }
                initialized[r.0] = true;
            }
        }
        if let Work::Render { target, .. } = work {
            initialized[target.0] = true;
        }
    }
    if !initialized[result.resource.0] {
        return Err(Error::InvalidParameter(
            "evaluation result is not initialized",
        ));
    }

    let mut first = fragment
        .resources
        .iter()
        .map(|storage| {
            if storage.starts_initialized() {
                0
            } else {
                usize::MAX
            }
        })
        .collect::<Vec<_>>();
    let mut last = vec![0; fragment.resources.len()];
    for (index, work) in fragment.work.iter().enumerate() {
        for Resource(id) in work.resources() {
            first[id] = first[id].min(index);
            last[id] = last[id].max(index);
        }
    }
    first[result.resource.0] = first[result.resource.0].min(end);
    last[result.resource.0] = end;

    // Queue writes precede submission of this command buffer. Uploaded source data and
    // immutable constants cannot alias storage merely because encoded uses do not overlap.
    for work in &fragment.work {
        if let Work::Upload { output, .. } = work {
            first[output.resource.0] = 0;
            last[output.resource.0] = end;
        }
    }
    for (id, storage) in fragment.resources.iter().enumerate() {
        if matches!(storage, Storage::Uniform(_) | Storage::Data(_)) {
            first[id] = 0;
            last[id] = end;
        }
    }

    let mut order = (0..first.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| first[i]);
    let mut slots: Vec<Storage> = Vec::new();
    let mut occupied_until: Vec<usize> = Vec::new();
    let mut assignment = vec![0; first.len()];
    for id in order {
        if first[id] == usize::MAX {
            return Err(Error::InvalidParameter("unused fragment resource"));
        }
        let storage = &fragment.resources[id];
        let available = slots
            .iter()
            .enumerate()
            .filter(|(s, prior)| occupied_until[*s] < first[id] && prior.can_hold(storage))
            .min_by_key(|(_, prior)| prior.bytes())
            .map(|(s, _)| s);
        let slot = available.unwrap_or_else(|| {
            slots.push(storage.clone());
            occupied_until.push(0);
            slots.len() - 1
        });
        assignment[id] = slot;
        occupied_until[slot] = last[id];
    }

    Ok(Tile {
        fragment,
        result,
        slots,
        assignment,
        last_use: last,
    })
}
