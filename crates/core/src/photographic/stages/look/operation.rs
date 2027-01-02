//! Immutable 3D-LUT resources and photographic Look operations.
use crate::{
    Error,
    colour_treatments::{Lut3D, LutId},
};
use std::sync::{Arc, Mutex};
use wgpu::util::DeviceExt;

#[cfg(any(feature = "render", test))]
use crate::evaluation::{CellRegion, Domain, Operation, Read, RetainedKey, Tiling, Value, value};

#[cfg(feature = "render")]
mod cache;
#[cfg(all(feature = "project", feature = "render"))]
mod reproduction;

#[cfg(feature = "render")]
pub struct Looks {
    device: wgpu::Device,
    cache: Arc<Mutex<cache::Cache>>,
    // Keep the current pair hot without taking the upload lock on pressure or a bake hit.
    recent: Mutex<Option<Vec<Arc<Lut>>>>,
    #[cfg(feature = "project")]
    reproductions: Mutex<reproduction::Reproductions>,
    #[cfg(test)]
    uploads: std::sync::atomic::AtomicU64,
}

#[cfg(feature = "render")]
impl Looks {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            device: device.clone(),
            cache: Arc::default(),
            recent: Mutex::new(Some(Vec::new())),
            #[cfg(feature = "project")]
            reproductions: Mutex::default(),
            #[cfg(test)]
            uploads: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub(crate) fn set_retention(&self, enabled: bool) {
        let mut recent = self.recent.lock().unwrap();
        if enabled != recent.is_some() {
            *recent = enabled.then(Vec::new);
        }
    }

    fn remember(&self, lut: &Arc<Lut>) {
        if let Some(recent) = self.recent.lock().unwrap().as_mut() {
            // An imported LUT and a Reproduction can occur together. Count numeric
            // resources, not selections, photographs or users of the same upload.
            recent.retain(|other| other.id() != lut.id());
            if recent.len() == 2 {
                recent.remove(0);
            }
            recent.push(lut.clone());
        }
    }

    pub fn apply(
        &self,
        image: Value,
        chain: &crate::colour_treatments::LutChain,
    ) -> Result<Value, Error> {
        chain.assets().try_fold(image, |image, asset| {
            Ok(Self::apply_lut(image, self.resource(asset.lut())?))
        })
    }

    pub(crate) fn apply_lut(image: Value, look: Arc<Lut>) -> Value {
        Value::from_operation(image.domain(), Some(image), LookOperation { look })
    }

    #[cfg(test)]
    pub(crate) fn uploads(&self) -> u64 {
        self.uploads.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn live_resources(&self) -> usize {
        self.cache.lock().unwrap().live()
    }

    #[cfg(feature = "project")]
    pub(crate) async fn imported(&self, lut: &Lut3D) -> Result<Arc<Lut>, Error> {
        // A speculative first poll must neither upload nor wait on another upload.
        let ready = self
            .cache
            .try_lock()
            .ok()
            .and_then(|cache| cache.cached(lut.id()));
        if let Some(value) = ready {
            self.remember(&value);
            return Ok(value);
        }
        futures_lite::future::yield_now().await;
        self.resource(lut)
    }

    pub(crate) fn resource(
        &self,
        lut: &crate::colour_treatments::Lut3D,
    ) -> Result<Arc<Lut>, Error> {
        let (value, _uploaded) = self.cache.lock().unwrap().get(&self.device, lut)?;
        #[cfg(test)]
        if _uploaded {
            self.uploads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.remember(&value);
        Ok(value)
    }
}

#[cfg(feature = "render")]
pub(crate) fn applied_luts(image: &Value) -> Vec<Arc<Lut>> {
    // Output composition places looks on the unary path before the display endpoint.
    let mut luts = Vec::new();
    let mut node = Some(image);
    while let Some(image) = node {
        if let Some(operation) = image.operation_as::<LookOperation>() {
            luts.push(operation.look.clone());
        }
        node = image.unary_input();
    }
    luts.reverse();
    luts
}

#[cfg(any(feature = "render", test))]
struct LookOperation {
    look: Arc<Lut>,
}

#[cfg(any(feature = "render", test))]
impl Operation for LookOperation {
    fn key(&self) -> Option<RetainedKey> {
        {
            #[derive(Debug, PartialEq, Hash)]
            struct Content(crate::colour_treatments::LutId);
            Some(RetainedKey::new(Content(self.look.id())))
        }
    }

    fn reads(&self, r: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        Ok(vec![Read::new(0, r)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: Tiling,
    ) -> Result<Option<value::Calculation>, crate::evaluation::Error> {
        let inputs = value::Calculation::references(inputs);
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?],
            self.look.calculation(domain.grid.coverage != 0),
        )
        .map(Some)
    }
}

#[cfg(test)]
mod sampling_fixture;
#[cfg(test)]
pub(crate) use sampling_fixture::sample_lut;

fn calculation(
    id: LutId,
    parameters: Parameters,
    nodes: crate::evaluation::FunctionBinding,
) -> crate::evaluation::value::Operation {
    use crate::evaluation::{Function, value};
    let code = [
        include_str!("arguments.wgsl"),
        include_str!("value.wgsl"),
        "fn pixel(cell:vec2i,position:vec2f,value:vec4f)->vec4f {return look_pixel(value);}",
    ]
    .join("\n");
    let captures = Function::new(code.clone(), "pixel").with_uniform(3, &parameters);
    let mut bindings = captures.bindings;
    bindings.push((2, nodes));
    value::Operation::new(
        "ACEScct/AP1 tetrahedral look v1",
        id,
        code,
        "pixel",
        value::Access::Pointwise,
    )
    .with_bindings(bindings)
}

fn prewarm_calculation(coverage: bool) -> crate::evaluation::value::Operation {
    let parameters = Parameters {
        minimum: [0.; 4],
        maximum: [1.; 4],
        reciprocal: [1.; 4],
        tone: [0.; 4],
        dimensions: [0, 2, 0, u32::from(coverage)],
    };
    calculation(
        LutId([0; 32]),
        parameters,
        crate::evaluation::FunctionBinding::Storage(bytemuck::cast_slice(&[[0f32; 4]; 8]).into()),
    )
}

#[cfg(feature = "render")]
pub(crate) fn prewarm_value(input: Value) -> Result<Value, Error> {
    let domain = input.domain();
    value::pointwise(input, prewarm_calculation(domain.grid.coverage != 0)).map_err(Into::into)
}

pub struct Lut {
    buffer: wgpu::Buffer,
    minimum: [f32; 3],
    maximum: [f32; 3],
    tone: [f32; 4],
    size: u32,
    id: LutId,
}

impl Lut {
    /// Validate buffer sizes before uploading an imported or generated LUT.
    pub fn require_limits(limits: &wgpu::Limits, look: &Lut3D) -> Result<(), Error> {
        let bytes = look.nodes().len() as u64 * 16;
        if bytes > limits.max_storage_buffer_binding_size || bytes > limits.max_buffer_size {
            return Err(Error::Gpu(
                "look exceeds this device's resource limits".into(),
            ));
        }
        Ok(())
    }

    pub fn new(device: &wgpu::Device, look: &Lut3D) -> Result<Arc<Self>, Error> {
        Self::require_limits(&device.limits(), look)?;
        let nodes = look
            .nodes()
            .iter()
            .map(|p| [p[0], p[1], p[2], 0.])
            .collect::<Vec<_>>();
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("immutable ACEScct/AP1 look samples"),
            contents: bytemuck::cast_slice(&nodes),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let (minimum, maximum) = look.domain();
        Ok(Arc::new(Self {
            buffer,
            minimum,
            maximum,
            tone: look.coordinates().tone(),
            size: look.size(),
            id: look.id(),
        }))
    }

    pub(crate) fn calculation(&self, coverage: bool) -> crate::evaluation::value::Operation {
        calculation(
            self.id,
            self.parameters(coverage),
            crate::evaluation::FunctionBinding::Shared(crate::evaluation::Shared::Buffer(
                self.buffer.clone(),
            )),
        )
    }

    fn parameters(&self, coverage: bool) -> Parameters {
        Parameters {
            minimum: [self.minimum[0], self.minimum[1], self.minimum[2], 0.],
            maximum: [self.maximum[0], self.maximum[1], self.maximum[2], 0.],
            reciprocal: std::array::from_fn(|i| {
                if i < 3 {
                    1. / (self.maximum[i] - self.minimum[i])
                } else {
                    0.
                }
            }),
            tone: self.tone,
            dimensions: [0, self.size, 0, u32::from(coverage)],
        }
    }
    pub fn id(&self) -> LutId {
        self.id
    }

    pub fn byte_len(&self) -> u64 {
        self.buffer.size()
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Parameters {
    minimum: [f32; 4],
    maximum: [f32; 4],
    reciprocal: [f32; 4],
    tone: [f32; 4],
    dimensions: [u32; 4],
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{Lut, sample_lut};
    use crate::colour_treatments::Lut3D;
    use glam::DVec3;

    fn decode(x: f64) -> f64 {
        if x <= 0.155251141552511 {
            (x - 0.0729055341958355) / 10.5402377416545
        } else {
            (17.52 * x - 9.72).exp2()
        }
    }

    fn encode(x: f64) -> f64 {
        if x <= 0.0078125 {
            10.5402377416545 * x + 0.0729055341958355
        } else {
            (x.log2() + 9.72) / 17.52
        }
    }

    #[test]
    fn resource_admission_is_allocation_free_and_checks_storage_and_buffer_limits() {
        let look = Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4; 3]; 8]).unwrap();
        let mut limits = wgpu::Limits {
            max_storage_buffer_binding_size: 128,
            max_buffer_size: 128,
            ..Default::default()
        };
        Lut::require_limits(&limits, &look).unwrap();
        limits.max_storage_buffer_binding_size = 127;
        assert!(Lut::require_limits(&limits, &look).is_err());
        limits.max_storage_buffer_binding_size = 128;
        limits.max_buffer_size = 127;
        assert!(Lut::require_limits(&limits, &look).is_err());
    }

    #[test]
    fn tetrahedral_hinges_cover_all_orders_ties_edges_clipping_and_nonfinite_passthrough() {
        pollster::block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::METAL,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            let adapter = instance.request_adapter(&Default::default()).await.unwrap();
            let (device, queue) =
                crate::gpu::submission::request_device(&adapter, &Default::default())
                    .await
                    .unwrap();
            let mut nodes = Vec::new();
            // These corner products have tetrahedral interpolants min(r,g), min(g,b),
            // min(b,r). Trilinear interpolation instead returns the interior products.
            for b in 0..2 {
                for g in 0..2 {
                    for r in 0..2 {
                        nodes.push([(r * g) as f32, (g * b) as f32, (b * r) as f32]);
                    }
                }
            }
            let cpu = Lut3D::new(2, [-0.5; 3], [1.; 3], nodes).unwrap();
            let context = crate::evaluation::Context::new(&device, Default::default());
            let mut input = Vec::new();
            for r in [-0.4, 0.2, 0.9] {
                for g in [-0.3, 0.3, 0.8] {
                    for b in [-0.2, 0.4, 0.7] {
                        input.push([decode(r) as f32, decode(g) as f32, decode(b) as f32, 8.]);
                    }
                }
            }
            for point in [
                [-0.5; 3],
                [1.; 3],
                [0.25; 3],
                [0.25, 0.25, 0.75],
                [0.25, 0.75, 0.25],
                [0.75, 0.25, 0.25],
                [-0.5, 0.25, 1.],
                [1., -0.5, 0.25],
            ] {
                let point = point.map(|value| decode(value) as f32);
                input.push([point[0], point[1], point[2], 8.]);
            }
            input.extend([
                [-0.06, 0.18, 36_000., 8.],
                [-f32::MAX, f32::MAX, 0.18, 8.],
                [f32::NAN, 0.18, 0.7, 8.],
                [f32::INFINITY, 0.18, 0.7, 8.],
                [f32::NEG_INFINITY, 0.18, 0.7, 8.],
            ]);
            let values = sample_lut(&context, &queue, &cpu, &input);
            for (actual, x) in values.iter().zip(&input) {
                if !x[0].is_finite() {
                    assert_eq!(actual.map(f32::to_bits), x.map(f32::to_bits));
                    continue;
                }
                let scene = DVec3::new(x[0] as f64, x[1] as f64, x[2] as f64);
                let position = (scene.map(encode).clamp(DVec3::splat(-0.5), DVec3::ONE)
                    + DVec3::splat(0.5))
                    / 1.5;
                let expected = DVec3::new(
                    position.x.min(position.y),
                    position.y.min(position.z),
                    position.z.min(position.x),
                )
                .map(decode);
                assert!((cpu.apply(scene).unwrap() - expected).abs().max_element() < 1e-10);
                for c in 0..3 {
                    assert!(
                        (actual[c] as f64 - expected[c]).abs() < 2e-5 + 2e-4 * expected[c].abs(),
                        "{x:?} {actual:?} {expected:?}"
                    );
                }
                assert_eq!(actual[3], 8.);
            }
        });
    }
}
