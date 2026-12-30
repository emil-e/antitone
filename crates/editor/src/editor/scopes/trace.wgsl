override BINS: u32;

@group(0) @binding(0)
var<storage, read> trace: array<vec4f>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @interpolate(flat)
    @location(1) channel: u32,
}

@vertex
fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) channel: u32) -> Vertex {
    let xy = array<vec2f, 3>(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.))[i];
    let uv = vec2f(xy.x * .5 + .5, .5 - xy.y * .5);
    return Vertex(vec4f(xy, 0., 1.), uv, channel);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4f {
    let position = input.uv * f32(BINS);
    let xy = min(vec2u(max(position, vec2f(0.))), vec2u(BINS - 1u));
    let bin = trace[xy.y * BINS + xy.x];
    var rgb = select(bin.rgb, bin.aaa, input.channel == 1u);

    // Balance stacks two short plots. Sampling only the pixel centre can
    // skip a thin distribution (even a perfectly neutral row) entirely.
    let half_pixel = .5 * fwidth(position);
    if input.channel >= 2u {
        let start = vec2u(max(floor(position - half_pixel), vec2f(0.)));
        let end = min(vec2u(ceil(position + half_pixel)), vec2u(BINS));
        let axis = input.channel - 2u;
        var peak = bin[axis];
        for(var y = start.y; y < end.y; y++) {
            for(var x = start.x; x < end.x; x++) {
                peak = max(peak, trace[y * BINS + x][axis]);
            }
        }
        rgb = vec3f(.93, .96, 1.) * peak;
    }
    return vec4f(max(vec3f(.025), rgb), 1.);
}
