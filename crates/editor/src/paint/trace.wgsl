override BINS: u32;

@group(0) @binding(0)
var<storage, read> trace: array<vec4f>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @interpolate(flat)
    @location(1) luma: u32,
}

@vertex
fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) luma: u32) -> Vertex {
    let xy = array<vec2f, 3>(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.))[i];
    let uv = vec2f(xy.x * .5 + .5, .5 - xy.y * .5);
    return Vertex(vec4f(xy, 0., 1.), uv, luma);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4f {
    let xy = min(vec2u(max(input.uv, vec2f(0.)) * f32(BINS)), vec2u(BINS - 1u));
    let bin = trace[xy.y * BINS + xy.x];
    let rgb = select(bin.rgb, bin.aaa, input.luma != 0u);
    return vec4f(max(vec3f(.025), rgb), 1.);
}
