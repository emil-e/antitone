@group(0) @binding(0)
var<storage, read> image: array<vec4f>;
@group(0) @binding(4)
var<uniform> layout_info: vec4u;
@group(0) @binding(5)
var<storage, read_write> trace: array<vec4f>;

fn image_size() -> vec2u {
    return layout_info.xy;
}

fn image_pixel(xy: vec2u) -> vec4f {
    return attachment_pixel(image[xy.y * layout_info.x + xy.x], layout_info.z);
}

@compute @workgroup_size(64)
fn clear(@builtin(global_invocation_id) id: vec3u) {
    atomicStore(&bins[id.x], 0u);
    if id.x == 0u {
        atomicStore(&totals[0], 0u);
    }
}

@compute @workgroup_size(64)
fn resolve(@builtin(global_invocation_id) id: vec3u) {
    let rgb = vector_trace(atomicLoad(&bins[id.x]), atomicLoad(&totals[0]), p.luma_gain.w);
    trace[id.x] = vec4f(max(vec3f(.025), rgb), 1.);
}
