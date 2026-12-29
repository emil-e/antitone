//! Callable image sampling: virtual images can cross operations without a buffer per node.

use super::CellRegion as Rect;
use super::*;

mod library;
mod linkage;
mod parsed;
#[cfg(test)]
pub(super) use parsed::testing as library_testing;
pub(super) use parsed::{Libraries, Library};

#[derive(Clone)]
pub(crate) enum SampleInput {
    Raster(PlannedImage),
    Callable(Sampled),
}

pub(crate) enum Access {
    Raster,
    Callable,
}

const ATTACHMENT_VERTEX: &str = r#"
@vertex
fn main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let corners = array<vec2f, 3>(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.));
    return vec4f(corners[i], 0., 1.);
}
"#;

/// Image samplers return vec4f on their declared grid; the value compiler also uses
/// typed unit-local records. Code/resources are explicit; mathematics stays opaque.
#[derive(Clone)]
pub(crate) struct Sampled {
    pub code: Arc<str>,
    pub symbol: String,
    pub sampling_work: u64,
    pub bindings: Vec<(u32, Binding)>,
}

impl Sampled {
    pub fn raster(fragment: &mut Fragment, image: PlannedImage) -> Self {
        Self::buffer(fragment, image.region, Binding::Read(image.resource))
    }

    pub(super) fn buffer(fragment: &mut Fragment, region: Rect, pixels: Binding) -> Self {
        Self::buffer_type(fragment, region, pixels, "vec4f")
    }

    pub(super) fn buffer_type(
        fragment: &mut Fragment,
        region: Rect,
        pixels: Binding,
        ty: &str,
    ) -> Self {
        let parameters = fragment.uniform(&region.packed());
        Self {
            code: r#"
@group(0) @binding(32)
var<storage, read> sample_pixels: array<vec4f>;

@group(0) @binding(33)
var<uniform> sample_rectangle: vec4u;

fn sample_buffer(p: vec2i) -> vec4f {
    let local = p - vec2i(sample_rectangle.xy);
    return sample_pixels[u32(local.y) * sample_rectangle.z + u32(local.x)];
}
"#
            .replace("vec4f", ty)
            .into(),
            symbol: "sample_buffer".into(),
            sampling_work: 1,
            bindings: vec![(32, pixels), (33, parameters)],
        }
    }

    pub(super) fn render(
        self,
        fragment: &mut Fragment,
        output: PlannedImage,
        write: TextureWrite,
    ) -> Result<(), Error> {
        let mut slot = 64;
        let sample = self.namespaced(fragment, "attachment_", &mut slot)?;
        let region = fragment.uniform(&[output.region.packed(), [write.parameter, 0, 0, 0]]);
        let code = format!(
            r#"
{}
{}
{}
@group(0) @binding({slot}) var<uniform> attachment_region:array<vec4u,2>;
@fragment fn present_main(@builtin(position) position:vec4f)->@location(0) vec4f {{
    let cell=bitcast<vec2i>(attachment_region[0].xy)+vec2i(position.xy);
    return attachment_pixel({}(cell), attachment_region[1].x);
}}
"#,
            sample.code, ATTACHMENT_VERTEX, write.code, sample.symbol
        );
        let mut bindings = sample.bindings;
        bindings.push((slot, region));
        fragment.work.push(Work::Render {
            program: RenderProgram::Shader(code.into()),
            bindings,
            target: output.resource,
        });
        Ok(())
    }

    pub fn materialize(self, fragment: &mut Fragment, output: PlannedImage) -> Result<(), Error> {
        self.materialize_type(fragment, output, "vec4f")
    }

    pub(super) fn materialize_type(
        self,
        fragment: &mut Fragment,
        output: PlannedImage,
        ty: &str,
    ) -> Result<(), Error> {
        let parameters = fragment.uniform(&output.region.packed());
        let call = format!("{}(vec2i(p))", self.symbol);
        let code = format!(
            r#"
{}
@group(0) @binding(21) var<storage, read_write> sample_result: array<{ty}>;
@group(0) @binding(22) var<uniform> sample_output: vec4u;

@compute @workgroup_size(64)
fn sample_main(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {{
    let index = id.x + id.y * groups.x * 64u;
    if index >= sample_output.z * sample_output.w {{
        return;
    }}

    let p = sample_output.xy + vec2u(index % sample_output.z, index / sample_output.z);
    sample_result[index] = {call};
}}
"#,
            self.code
        );
        let mut bindings = self.bindings;
        if bindings.iter().any(|(slot, _)| *slot == 21 || *slot == 22) {
            return Err(Error::InvalidParameter(
                "sample code collides with materialization ABI",
            ));
        }
        bindings.extend([(21, Binding::Write(output.resource)), (22, parameters)]);
        fragment.compute_sampled(
            code,
            "sample_main",
            bindings,
            output.cells(),
            self.sampling_work,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::util::DeviceExt;

    #[test]
    fn a_texture_sink_can_map_all_four_components_without_a_coverage_policy() {
        let (device, queue) = crate::evaluation::test_device();
        let context = Context::new(&device, CachePolicy::default());
        let bounds = CellRegion::new([0, 0], [1, 1]);
        let grid = Grid {
            coverage: 8,
            ..Grid::axis_aligned([0.; 2], [1.; 2])
        };
        let image = borrowed_input(Domain {
            bounds: Some(bounds),
            grid,
        });
        let pixels = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::bytes_of(&[-1.5f32, 0.25, 4., 0.]),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let size = wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let request = context
            .request(image, Region { bounds, grid }, Tiling { tile: [1, 1] })
            .unwrap();
        let recorded = context
            .record_to_texture(
                request,
                context.materializations(),
                vec![],
                &texture,
                TextureWrite {
                    code: "fn attachment_pixel(p: vec4f, argument: u32) -> vec4f { return p.wzyx + vec4f(f32(argument)); }",
                    parameter: 2,
                },
            )
            .unwrap();
        let mut encoder = device.create_command_encoder(&Default::default());
        recorded
            .encode_work(&device, &mut encoder, &[&pixels])
            .unwrap();
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &output,
                layout: Default::default(),
            },
            size,
        );
        queue.submit([encoder.finish()]);
        assert_eq!(read_buffer(&device, &queue, &output), [[2., 6., 2.25, 0.5]]);
    }
}
