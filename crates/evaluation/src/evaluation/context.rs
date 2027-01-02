//! Device-scoped evaluation policy; optional retention is separate from required work budgets.
use antitone_gpu::allocation::DeviceAllocationExt;

use super::CellRegion;
use super::*;

mod gpu;
mod production;
mod readback;
mod unit;
pub(crate) use production::{Production, Worker};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachePolicy {
    /// Optional image and generated-resource payload bytes across evaluation scopes.
    /// Zero keeps only required active inputs and working storage.
    pub generated_bytes: u64,
}

impl Default for CachePolicy {
    fn default() -> Self {
        Self {
            generated_bytes: 256 << 20,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub bounds: CellRegion,
    pub grid: Grid,
}

#[cfg(test)]
mod batch;
mod batch_units;
mod materialize;
mod source_residency;
mod traversal;
#[cfg(any(test, feature = "test-fixtures"))]
pub use traversal::Traversal;
pub use traversal::{BlockProbe, InputLayoutChanges, Scanlines};
mod prepared;
#[cfg(any(test, feature = "test-fixtures"))]
pub use prepared::RecordedImage;
pub use prepared::{Completion, GpuImage};

#[derive(Clone)]
pub struct Context {
    device: wgpu::Device,
    pub(crate) programs: Arc<Programs>,
    retention: cache::Allowance,
    products: Materializations,
    source_texture_limit: u64,
}

impl Context {
    /// Per-run whole-source upload allowance when device memory capacity is unknown.
    pub const DEFAULT_SOURCE_TEXTURE_LIMIT: u64 = 768 << 20;

    pub fn new(device: &wgpu::Device, policy: CachePolicy) -> Self {
        let programs = Arc::new(Programs::default());
        let retention = cache::Allowance::new(policy.generated_bytes);
        Self {
            device: device.clone(),
            products: Materializations::new(programs.clone(), retention.clone()),
            programs,
            retention,
            source_texture_limit: Self::DEFAULT_SOURCE_TEXTURE_LIMIT,
        }
    }

    /// Limit automatic whole-source uploads to this many payload bytes per run,
    /// independently of optional retention across runs.
    pub fn with_source_texture_limit(mut self, bytes: u64) -> Self {
        self.source_texture_limit = bytes;
        self
    }

    /// Isolated stores for reservation, eviction and supplied-value fixtures.
    #[cfg(test)]
    pub fn test_materializations(&self, retain: bool) -> Materializations {
        Materializations::new(
            self.programs.clone(),
            if retain {
                self.retention.clone()
            } else {
                cache::Allowance::new(0)
            },
        )
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Shader programs held by this device context. Evicting image values does not evict programs.
    pub fn compiled_program_count(&self) -> usize {
        self.programs.len()
    }

    pub fn cache_policy(&self) -> CachePolicy {
        CachePolicy {
            generated_bytes: self.retention.limit(),
        }
    }

    pub fn set_retention_limit(&self, bytes: u64) {
        if self.retention.limit() != bytes {
            self.products.set_retention_limit(bytes);
        }
    }

    /// Shared in-flight production, live-value discovery and byte-bounded optional retention.
    pub fn materializations(&self) -> Materializations {
        self.products.clone()
    }

    /// Payload bytes owned by admitted reusable values, not total GPU allocation.
    pub fn evict_optional(&self) {
        self.materializations().evict_optional();
    }

    pub fn retained_bytes(&self) -> u64 {
        self.retention.bytes()
    }

    // A mathematical demand has no device affinity. Bind it at the execution
    // boundary, not when the consumer captures its image and bounds.
    fn bind(&self, mut demand: Demand) -> Demand {
        demand.job = demand
            .job
            .with_limits(self.device.limits())
            .with_materializations(self.materializations());
        demand
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn request_full(&self, image: Value) -> Result<Demand, Error> {
        Ok(self.bind(Demand::full(image)?))
    }

    /// Force a partition for execution and equivalence fixtures.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn request(
        &self,
        image: impl Into<Value>,
        region: Region,
        budget: Tiling,
    ) -> Result<Demand, Error> {
        let image = image.into();
        if image.domain().grid != region.grid {
            return Err(Error::InvalidParameter(
                "requested grid differs from composed image",
            ));
        }
        Ok(self.bind(Demand::partition(image, region.bounds, budget)?))
    }

    pub fn require_device(&self, device: &wgpu::Device) -> Result<(), Error> {
        if device != &self.device {
            return Err(Error::InvalidParameter(
                "evaluation belongs to a different GPU device",
            ));
        }
        Ok(())
    }

    /// Compile declared shader work without acquiring or allocating its image resources.
    pub(crate) fn prewarm(&self, work: &[Work]) -> Result<(), Error> {
        self.executor().compile_work(&self.device, work)
    }

    /// Prepare component-generated code without acquiring pixels or allocating working images.
    pub fn prewarm_image(&self, image: Value) -> Result<(), Error> {
        let evaluation = self.bind(Demand::full(image)?);
        for plan in evaluation.plans() {
            for tile in plan?.tiles {
                self.prewarm(&tile.fragment.work)?;
            }
        }
        Ok(())
    }

    pub(crate) fn executor(&self) -> Executor {
        Executor::with_scope(self.programs.clone(), self.materializations())
    }

    pub fn prewarm_texture(&self, image: Value, write: TextureWrite) -> Result<(), Error> {
        let region = image.domain().finite()?;
        let texture = self.device.try_create_texture(&wgpu::TextureDescriptor {
            label: Some("attachment program preparation"),
            size: wgpu::Extent3d {
                width: region.width,
                height: region.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })?;
        let job = Job::new(
            image,
            region,
            Tiling {
                tile: [region.width, region.height],
            },
        )?
        .with_policy(Policy::Composed)
        .with_limits(self.device.limits());
        for tile in job.texture_plan(&texture, write)?.tiles {
            self.prewarm(&tile.fragment.work)?;
        }
        Ok(())
    }

    pub(crate) fn record_work(
        &self,
        fragment: Fragment,
        result: PlannedImage,
    ) -> Result<Recorded, Error> {
        self.executor()
            .prepare(&self.device, Plan::from_work(fragment, result)?)
    }

    pub fn encode_work(
        &self,
        fragment: Fragment,
        result: PlannedImage,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &[&wgpu::Buffer],
    ) -> Result<(), Error> {
        self.record_work(fragment, result)?
            .encode_work(&self.device, encoder, inputs)
            .map(|_| ())
    }

    pub fn submit(
        &self,
        queue: &antitone_gpu::submission::Queue,
        encoder: wgpu::CommandEncoder,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<()>, Error> {
        self.submit_with(queue, encoder, cancelled, || {})
    }

    pub(crate) fn submit_with(
        &self,
        queue: &antitone_gpu::submission::Queue,
        encoder: wgpu::CommandEncoder,
        cancelled: impl Fn() -> bool,
        submitted: impl FnOnce(),
    ) -> Result<Option<()>, Error> {
        if cancelled() {
            return Ok(None);
        }
        execute::submit(&self.device, queue, encoder, submitted)?;
        Ok((!cancelled()).then_some(()))
    }

    fn stream_demand(&self, demand: &Demand) -> Result<Demand, Error> {
        #[cfg(any(test, feature = "test-fixtures"))]
        if demand.job.materializations().is_some() {
            return Ok(demand.clone());
        }
        let tiling = Tiling::for_stream(demand, &self.device.limits(), u32::MAX)?;
        Ok(self.bind(demand.clone()).with_tiling(tiling))
    }

    /// Evaluate captured source/composition pixels on their declared grid into bounded GPU sinks.
    /// Sinks own publication; callers keep their writes private until successful completion.
    pub fn evaluate(
        &self,
        queue: &antitone_gpu::submission::Queue,
        evaluation: &Demand,
        cancelled: impl Fn() -> bool,
        sink: impl FnMut(&mut wgpu::CommandEncoder, PlannedImage, &wgpu::Buffer) -> Result<(), Error>,
    ) -> Result<Option<WorkCounts>, Error> {
        self.evaluate_with(
            queue,
            evaluation,
            cancelled,
            Sink {
                encode: sink,
                submitted: || {},
            },
        )
    }

    /// Arm sink readback after each submission, before waiting for that bounded unit.
    pub fn evaluate_with<E, S>(
        &self,
        queue: &antitone_gpu::submission::Queue,
        evaluation: &Demand,
        cancelled: impl Fn() -> bool,
        mut sink: Sink<E, S>,
    ) -> Result<Option<WorkCounts>, Error>
    where
        E: FnMut(&mut wgpu::CommandEncoder, PlannedImage, &wgpu::Buffer) -> Result<(), Error>,
        S: FnMut(),
    {
        if cancelled() {
            return Ok(None);
        }
        let check = || {
            if cancelled() {
                Err(Error::Cancelled)
            } else {
                Ok(())
            }
        };
        let mut run = || {
            let mut stream =
                self.stream(queue, self.stream_demand(evaluation)?, u32::MAX, check)?;
            let mut total = WorkCounts::default();
            while stream.next_region().is_some() {
                total.include(stream.deliver_image(
                    Sink {
                        encode: &mut sink.encode,
                        submitted: &mut sink.submitted,
                    },
                    BlockProbe::default(),
                )?);
            }
            Ok(Some(total))
        };
        match run() {
            Err(Error::Cancelled) if cancelled() => Ok(None),
            result => result,
        }
    }
}

/// An immutable requested region of a source-bearing captured composition, lowered lazily.
#[derive(Clone)]
pub struct Demand {
    job: Job,
    retain: bool,
    texture: Option<TextureWrite>,
}

impl Demand {
    pub fn full(image: Value) -> Result<Self, Error> {
        let bounds = image.domain().finite()?;
        Self::region(image, bounds)
    }

    pub fn region(image: Value, bounds: CellRegion) -> Result<Self, Error> {
        Self::partition(
            image,
            bounds,
            Tiling {
                tile: [bounds.width, bounds.height],
            },
        )
    }

    fn partition(image: Value, bounds: CellRegion, tiling: Tiling) -> Result<Self, Error> {
        if image.shape() != value::Shape::Pixel {
            return Err(Error::InvalidParameter(
                "record values cannot be requested as photographic images",
            ));
        }
        Ok(Self {
            job: Job::new(image, bounds, tiling)?.with_policy(Policy::Composed),
            retain: true,
            texture: None,
        })
    }

    /// Ask GPU image requests to also render the result to an RGBA32Float texture.
    /// The mapping affects only this delivery, not the value used for reuse.
    pub fn with_texture(mut self, write: TextureWrite) -> Self {
        self.texture = Some(write);
        self
    }

    /// Keep this result through its consumers, without requesting optional cache ownership.
    /// Independent requests and declared dependency units can still retain their values.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn without_retention(mut self) -> Self {
        self.retain = false;
        self
    }

    pub(super) fn request_policy(&self) -> super::materializations::RequestPolicy {
        super::materializations::RequestPolicy {
            retain: self.retain,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_policy(mut self, policy: Policy) -> Self {
        self.job = self.job.with_policy(policy);
        self
    }

    pub fn image(&self) -> &value::Value {
        self.job.image()
    }

    fn with_tiling(mut self, tiling: Tiling) -> Self {
        self.job = self.job.with_tiling(tiling);
        self
    }

    pub fn bounds(&self) -> CellRegion {
        self.job.region()
    }

    pub(in crate::evaluation) fn with_materializations(mut self, scope: Materializations) -> Self {
        self.job = self.job.with_materializations(scope);
        self
    }

    pub(crate) fn plans(&self) -> impl Iterator<Item = Result<Plan, Error>> + '_ {
        self.job.plans()
    }
}
