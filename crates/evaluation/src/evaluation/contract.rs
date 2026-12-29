//! Image nodes, operation contracts and declared GPU work. Shader bodies stay opaque to planning.

use super::CellRegion as Rect;
use super::*;
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Source-coordinate corner of grid cell (0, 0).
    pub origin: [f64; 2],
    pub axes: [[f64; 2]; 2],
    /// Declared source units per grid cell, independent of rounded affine vectors.
    pub pitch: [f64; 2],
    pub coverage: u32,
}

impl Hash for Grid {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.coverage.hash(state);
        for coordinate in self
            .origin
            .into_iter()
            .chain(self.axes.into_iter().flatten())
            .chain(self.pitch)
        {
            // Signed zero compares equal on a grid, so it must also hash equally.
            (if coordinate == 0. {
                0
            } else {
                coordinate.to_bits()
            })
            .hash(state);
        }
    }
}

impl Grid {
    pub fn axis_aligned(origin: [f64; 2], pitch: [f64; 2]) -> Self {
        Self {
            origin,
            axes: [[pitch[0], 0.], [0., pitch[1]]],
            pitch,
            coverage: 0,
        }
    }

    pub fn point(self, p: [f64; 2]) -> [f64; 2] {
        std::array::from_fn(|i| self.origin[i] + p[0] * self.axes[0][i] + p[1] * self.axes[1][i])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub struct Domain {
    /// Finite source-cell boundaries; reconstructed planes have no new viewport edge.
    pub bounds: Option<Rect>,
    pub grid: Grid,
}

impl Domain {
    pub fn contains_region(self, region: Rect) -> bool {
        region.validate().is_ok()
            && self
                .bounds
                .is_none_or(|bounds| bounds.contains_region(region))
    }

    pub fn finite(self) -> Result<Rect, Error> {
        self.bounds.ok_or(Error::InvalidParameter(
            "image has no finite sample boundary",
        ))
    }

    pub fn point(self, p: [f64; 2]) -> [f64; 2] {
        self.grid.point(p)
    }

    pub fn same_grid(self, other: Self) -> bool {
        self.grid == other.grid
    }
}

/// A downstream pixel mapping for texture delivery, independent of graph values.
/// WGSL defines `attachment_pixel(vec4f, u32) -> vec4f`; the executor passes the
/// caller's parameter unchanged.
#[derive(Clone, Copy)]
pub struct TextureWrite {
    pub code: &'static str,
    pub parameter: u32,
}

/// Immutable source samples on a captured domain.
pub trait Source: Send + Sync {
    fn domain(&self) -> Domain;

    fn identity(&self) -> Option<RetainedKey> {
        None
    }

    fn read(&self, region: Rect) -> Result<Vec<[f32; 4]>, Error>;

    /// Natural acquisition tiles, anchored at the finite source's origin.
    /// Reads still have their own exact coverage; tiles only describe reusable storage.
    fn acquisition_tile(&self) -> Option<[u32; 2]> {
        None
    }

    fn storage_format(&self) -> ImageFormat {
        ImageFormat::Rgba32Float
    }

    /// Write the same samples as `read` or `read_u16` directly into mapped storage.
    /// Rows start `pitch` bytes apart; padding between them is not sampled.
    fn write_rows(
        &self,
        region: Rect,
        format: ImageFormat,
        pitch: usize,
        mut output: wgpu::WriteOnly<'_, [u8]>,
    ) -> Result<(), Error> {
        let width = region.width as usize * format.pixel_bytes() as usize;
        let mut copy = |data: &[u8]| {
            if data.len() != width * region.height as usize {
                return Err(Error::InvalidParameter(
                    "source differs from admitted materialization layout",
                ));
            }
            for (y, row) in data.chunks_exact(width).enumerate() {
                output
                    .slice(y * pitch..y * pitch + width)
                    .copy_from_slice(row);
            }
            Ok(())
        };
        match format {
            ImageFormat::Rgba16Uint => copy(bytemuck::cast_slice(&self.read_u16(region)?)),
            ImageFormat::Rgba32Float => copy(bytemuck::cast_slice(&self.read(region)?)),
        }
    }

    /// Read the exact sample values when `storage_format` is `Rgba16Uint`.
    fn read_u16(&self, _region: Rect) -> Result<Vec<[u16; 4]>, Error> {
        Err(Error::InvalidParameter(
            "source does not provide unsigned 16-bit samples",
        ))
    }
}

/// One logical input region, identified by its position in the node's upstream calculations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    pub input: usize,
    pub region: Rect,
}

impl Read {
    pub fn new(input: usize, region: Rect) -> Self {
        Self { input, region }
    }
}

/// Declares logical upstream reads and work for a captured image operation.
pub trait Operation: std::any::Any + Send + Sync {
    /// Lower a captured mathematical definition to unit-local compiler expressions.
    fn calculation(
        self: std::sync::Arc<Self>,
        _inputs: &[crate::evaluation::value::Value],
        _domain: Domain,
        _output: Rect,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, Error> {
        Ok(None)
    }

    /// Select executable expressions using actual device representation limits.
    /// This can change coalescing, not the captured mathematics or raster grid.
    fn calculation_with_limits(
        self: Arc<Self>,
        inputs: &[value::Value],
        domain: Domain,
        output: Rect,
        tiling: Tiling,
        _limits: &wgpu::Limits,
    ) -> Result<Option<value::Calculation>, Error> {
        self.calculation(inputs, domain, output, tiling)
    }

    fn access(&self) -> value::Access {
        value::Access::Pointwise
    }

    fn reads(&self, _output: Rect) -> Result<Vec<Read>, Error> {
        Err(Error::InvalidParameter(
            "GPU primitive does not declare its inputs",
        ))
    }

    fn work_units(&self, output: Rect, _budget: Tiling) -> Result<WorkUnits, Error> {
        output.validate()?;
        // Ordinary GPU operations accept any admitted rectangle, including a consumer's halo.
        // Stages with intrinsic or streamed units override this decomposition.
        Ok(Box::new(std::iter::once(output)))
    }

    fn source(&self) -> Option<Arc<dyn Source>> {
        None
    }

    /// Mathematical arguments, independent of execution and physical storage.
    fn key(&self) -> Option<RetainedKey> {
        None
    }

    /// Describe content over the requested cells without expanding executable calculations.
    /// Disjoint requests may omit cells inside the enclosing output rectangle.
    fn describe(
        &self,
        output: Output,
        _inputs: &[crate::evaluation::value::Value],
        _requested: &[Rect],
    ) -> Result<Output, Error> {
        Ok(output)
    }
}

/// Mathematical provenance of an input, including anonymous captures. It owns no pixels
/// or executable calculation.
#[derive(Clone)]
pub struct OutputDependency(pub(super) Arc<Content>);

/// A requested mathematical result, without executable instructions or pixel ownership.
#[derive(Clone)]
pub struct Output {
    pub domain: Domain,
    pub region: Rect,
    pub(super) content: Arc<Content>,
}
impl Output {
    pub fn identity(&self) -> Option<&RetainedKey> {
        self.content.identity.as_ref()
    }

    pub fn same_value(&self, other: &Self) -> bool {
        self.content.same(&other.content)
    }

    pub fn dependency(&self) -> OutputDependency {
        OutputDependency(self.content())
    }

    /// Describe this same output using only the supplied mathematical dependencies.
    /// A regional operation can omit inputs that cannot influence the requested cells.
    pub fn with_dependencies(
        self,
        key: Option<RetainedKey>,
        dependencies: impl IntoIterator<Item = OutputDependency>,
    ) -> Self {
        Self::calculated(
            self.domain,
            self.region,
            key,
            dependencies.into_iter().map(|value| value.0),
        )
    }

    pub(super) fn content(&self) -> Arc<Content> {
        self.content.clone()
    }

    pub(crate) fn calculated(
        domain: Domain,
        region: Rect,
        key: Option<RetainedKey>,
        inputs: impl IntoIterator<Item = Arc<Content>>,
    ) -> Self {
        Self {
            domain,
            region,
            content: Content::new(domain, key, None, inputs),
        }
    }
}
impl std::fmt::Debug for Output {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Output")
            .field("domain", &self.domain)
            .field("region", &self.region)
            .field("identity", &self.identity())
            .finish()
    }
}
impl PartialEq for Output {
    fn eq(&self, other: &Self) -> bool {
        self.region == other.region && self.same_value(other)
    }
}

/// Mathematical content has no producer callback or physical allocation.
pub(crate) struct Content {
    pub(super) domain: Domain,
    pub(super) key: Option<RetainedKey>,
    capture: Option<value::Capture>,
    inputs: Vec<Arc<Content>>,
    pub(super) identity: Option<RetainedKey>,
}
impl Content {
    pub(super) fn new(
        domain: Domain,
        key: Option<RetainedKey>,
        capture: Option<value::Capture>,
        inputs: impl IntoIterator<Item = Arc<Content>>,
    ) -> Arc<Self> {
        let inputs: Vec<_> = inputs.into_iter().collect();
        let identity = key.clone().and_then(|operation| {
            Some(RetainedKey::new(ImageIdentity {
                domain,
                operation,
                upstream: inputs
                    .iter()
                    .map(|input| input.identity.clone())
                    .collect::<Option<Vec<_>>>()?,
            }))
        });
        let capture = key.is_none().then_some(capture).flatten();
        Arc::new(Self {
            domain,
            key,
            capture,
            inputs,
            identity,
        })
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        if let (Some(a), Some(b)) = (&self.identity, &other.identity) {
            return a == b;
        }
        self.domain == other.domain
            && match (&self.key, &other.key) {
                (Some(a), Some(b)) => a == b,
                (None, None) => self
                    .capture
                    .as_ref()
                    .zip(other.capture.as_ref())
                    .is_some_and(|(a, b)| a.same(b)),
                _ => false,
            }
            && self.inputs.len() == other.inputs.len()
            && self
                .inputs
                .iter()
                .zip(&other.inputs)
                .all(|(a, b)| a.same(b))
    }
}
impl Drop for Content {
    fn drop(&mut self) {
        // Children still own their keys while this parent releases its upstream key references.
        drop(self.identity.take());
        let mut pending = std::mem::take(&mut self.inputs);
        while let Some(input) = pending.pop() {
            if let Some(mut input) = Arc::into_inner(input) {
                drop(input.identity.take());
                pending.append(&mut input.inputs);
            }
        }
    }
}

#[derive(Debug, PartialEq, Hash)]
pub(super) struct ImageIdentity {
    domain: Domain,
    upstream: Vec<RetainedKey>,
    pub(super) operation: RetainedKey,
}

/// Pointwise ABI: fn(vec4f, vec2f) -> vec4f, preserving metadata in w.
/// Module symbols and bindings are private to the function. Evaluation links their namespaces
/// when composing calculations, whether the input is stored or callable.
#[derive(Clone)]
pub struct Function {
    pub code: Arc<str>,
    pub symbol: &'static str,
    pub bindings: Vec<(u32, FunctionBinding)>,
}

impl Function {
    pub fn new(code: impl Into<Arc<str>>, symbol: &'static str) -> Self {
        Self {
            code: code.into(),
            symbol,
            bindings: vec![],
        }
    }

    pub fn with_shared(mut self, slot: u32, resource: Shared) -> Self {
        self.bindings
            .push((slot, FunctionBinding::Shared(resource)));
        self
    }

    /// Capture parameter bytes without a device or shader specialization. Planning owns their
    /// uniform allocation and admission, just like other declared operation constants.
    /// The value's byte layout must match the shader's WGSL uniform declaration.
    pub fn with_uniform<T: bytemuck::Pod>(mut self, slot: u32, value: &T) -> Self {
        self.bindings.push((
            slot,
            FunctionBinding::Uniform(bytemuck::bytes_of(value).into()),
        ));
        self
    }

    /// Capture immutable storage bytes; their allocation follows the consuming plan.
    pub fn with_storage(mut self, slot: u32, bytes: impl Into<Arc<[u8]>>) -> Self {
        self.bindings
            .push((slot, FunctionBinding::Storage(bytes.into())));
        self
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum FunctionBinding {
    Shared(Shared),
    Uniform(Arc<[u8]>),
    Storage(Arc<[u8]>),
}

impl From<Shared> for FunctionBinding {
    fn from(value: Shared) -> Self {
        Self::Shared(value)
    }
}

impl FunctionBinding {
    pub(crate) fn lower(&self, fragment: &mut Fragment) -> Binding {
        match self {
            Self::Shared(value) => Binding::Shared(value.clone()),
            Self::Uniform(bytes) => {
                Binding::Uniform(fragment.resource(Storage::Uniform(bytes.clone())))
            }
            Self::Storage(bytes) => Binding::Read(fragment.resource(Storage::Data(bytes.clone()))),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Shared {
    Buffer(wgpu::Buffer),
    Texture(wgpu::TextureView),
    StorageTexture(wgpu::TextureView),
    Sampler(wgpu::Sampler),
    Image {
        image: Arc<ImageValue>,
        view: Option<wgpu::TextureView>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resource(pub usize);

/// A demanded region and symbolic resource within a plan, rather than an image expression.
#[derive(Clone, Copy, PartialEq)]
pub struct PlannedImage {
    pub resource: Resource,
    pub domain: Domain,
    pub region: Rect,
}

impl PlannedImage {
    pub fn size(self) -> [u32; 2] {
        [self.region.width, self.region.height]
    }

    pub fn cells(self) -> u32 {
        self.region.width * self.region.height
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Storage {
    Input {
        slot: usize,
        bytes: u64,
        writable: bool,
    },
    /// A caller-owned read-only image; its physical owner survives recorded consumers.
    ResidentBuffer(Arc<ImageValue>),
    Buffer(u64),
    Uniform(Arc<[u8]>),
    Data(Arc<[u8]>),
    Image {
        key: RetainedKey,
        layout: ImageLayout,
        pixels: Option<Arc<ImageValue>>,
    },
    Texture([u32; 2]),
    /// Caller-owned RGBA32Float attachment; lifetime follows recorded commands.
    RenderTarget(wgpu::Texture),
}

impl Storage {
    pub(crate) fn read_only(&self) -> bool {
        matches!(
            self,
            Self::Input {
                writable: false,
                ..
            } | Self::ResidentBuffer(_)
                | Self::Image {
                    pixels: Some(_),
                    ..
                }
        )
    }
    pub(crate) fn starts_initialized(&self) -> bool {
        matches!(
            self,
            Self::Uniform(_)
                | Self::Data(_)
                | Self::Input { .. }
                | Self::ResidentBuffer(_)
                | Self::Image {
                    pixels: Some(_),
                    ..
                }
        )
    }

    pub fn bytes(&self) -> u64 {
        match self {
            Self::Input { .. } | Self::ResidentBuffer(_) | Self::RenderTarget(_) => 0,
            Self::Buffer(bytes) => *bytes,
            Self::Image { layout, .. } => layout.bytes(),
            Self::Uniform(bytes) | Self::Data(bytes) => bytes.len() as u64,
            Self::Texture(size) => u64::from(size[0]) * u64::from(size[1]) * 16,
        }
    }

    pub fn can_hold(&self, next: &Self) -> bool {
        match (self, next) {
            (
                Self::Input {
                    bytes,
                    writable: true,
                    ..
                },
                Self::Buffer(next),
            ) => bytes >= next,
            (Self::Buffer(a), Self::Buffer(b)) => a >= b,
            (Self::Texture(a), Self::Texture(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Binding {
    Read(Resource),
    Write(Resource),
    Uniform(Resource),
    Texture(Resource),
    Shared(Shared),
}

impl Binding {
    pub fn local(&self) -> Option<Resource> {
        match self {
            Self::Read(r) | Self::Write(r) | Self::Uniform(r) | Self::Texture(r) => Some(*r),
            Self::Shared(_) => None,
        }
    }
}

#[derive(Clone)]
pub enum RenderProgram {
    Captured {
        pipeline: wgpu::RenderPipeline,
        layout: wgpu::BindGroupLayout,
    },
    Shader(Arc<str>),
}

#[derive(Clone)]
pub enum Work {
    Produce {
        image: value::Value,
        output: PlannedImage,
    },
    Upload {
        source: Arc<dyn Source>,
        output: PlannedImage,
    },
    Copy {
        source: Resource,
        target: Resource,
        source_offset: u64,
        target_offset: u64,
        bytes: u64,
    },
    Compute {
        code: Arc<str>,
        entry: &'static str,
        bindings: Vec<(u32, Binding)>,
        groups: [u32; 3],
        /// Declared sampling work per invocation, for retention cost only.
        sampling_work: u64,
        initialize: Option<Resource>,
        /// The enclosing recorded unit, including phases that write only private state.
        /// Unlike an initializer this conveys no permission to skip work.
        unit_output: Option<Resource>,
    },
    Render {
        program: RenderProgram,
        bindings: Vec<(u32, Binding)>,
        target: Resource,
    },
}

impl Work {
    pub fn resources(&self) -> Vec<Resource> {
        match self {
            Self::Upload { output, .. } | Self::Produce { output, .. } => vec![output.resource],
            Self::Copy { source, target, .. } => vec![*source, *target],
            Self::Compute { bindings, .. } => {
                bindings.iter().filter_map(|(_, b)| b.local()).collect()
            }
            Self::Render {
                bindings, target, ..
            } => bindings
                .iter()
                .filter_map(|(_, b)| b.local())
                .chain([*target])
                .collect(),
        }
    }
}

#[derive(Clone, Default)]
pub struct Fragment {
    programs: Option<Arc<Programs>>,
    pub(super) compilation: Compilation,
    pub resources: Vec<Storage>,
    pub work: Vec<Work>,
}

impl Fragment {
    pub(super) fn with_programs(programs: Option<Arc<Programs>>) -> Self {
        Self {
            programs,
            ..Self::default()
        }
    }

    pub(super) fn library(&self, code: &str) -> Result<Arc<sampling::Library>, Error> {
        match &self.programs {
            Some(programs) => programs.libraries.lookup(code, self.compilation),
            None => sampling::Library::parse(code).map(Arc::new),
        }
    }

    pub fn resource(&mut self, storage: Storage) -> Resource {
        if let Storage::Uniform(bytes) = &storage
            && let Some(index) = self
                .resources
                .iter()
                .position(|existing| matches!(existing,Storage::Uniform(other) if other==bytes))
        {
            return Resource(index);
        }
        let resource = Resource(self.resources.len());
        self.resources.push(storage);
        resource
    }

    pub fn image(&mut self, domain: Domain, region: Rect) -> PlannedImage {
        PlannedImage {
            resource: self.resource(Storage::Buffer(
                u64::from(region.width) * u64::from(region.height) * 16,
            )),
            domain,
            region,
        }
    }

    pub fn uniform<T: bytemuck::Pod>(&mut self, value: &T) -> Binding {
        Binding::Uniform(self.resource(Storage::Uniform(bytemuck::bytes_of(value).into())))
    }

    pub fn initialize(&mut self, resource: Resource) {
        let Some(Work::Compute { initialize, .. }) = self.work.last_mut() else {
            panic!("an initializer must be compute work");
        };
        *initialize = Some(resource);
    }

    /// Linear work with 64-thread groups. Kernels flatten the invocation ID as
    /// `id.x + id.y * num_workgroups.x * 64`, including the bounds check.
    pub fn compute(
        &mut self,
        code: impl Into<Arc<str>>,
        entry: &'static str,
        bindings: Vec<(u32, Binding)>,
        cells: u32,
    ) {
        self.compute_sampled(code, entry, bindings, cells, 1);
    }

    pub(super) fn compute_sampled(
        &mut self,
        code: impl Into<Arc<str>>,
        entry: &'static str,
        bindings: Vec<(u32, Binding)>,
        cells: u32,
        sampling_work: u64,
    ) {
        let initialize = bindings.iter().find_map(|(_, binding)| match binding {
            Binding::Write(resource)
                if matches!(self.resources[resource.0], Storage::Image { .. }) =>
            {
                Some(*resource)
            }
            _ => None,
        });
        let groups = cells.div_ceil(64);
        let width = groups.min(wgpu::Limits::default().max_compute_workgroups_per_dimension);
        self.work.push(Work::Compute {
            code: code.into(),
            entry,
            bindings,
            groups: [width, groups.div_ceil(width.max(1)), 1],
            sampling_work,
            initialize,
            unit_output: None,
        });
    }
}
