fn density(count: u32, total: u32, scale: f32) -> f32 {
    return clamp(log2(1. + f32(count) / max(f32(total), 1.) * scale) * .18, 0., 1.);
}

fn vector_trace(count: u32, total: u32, gain: f32) -> vec3f {
    // Amplification shrinks chroma bin area by gain²; display density, not bin occupancy.
    return vec3f(.93, .96, 1.) * density(count, total, 10000. * gain * gain);
}

const WAVEFORM = 0u;
const SCENE_VECTOR = 2u;

struct Parameters {
    source: vec4u, // width, height, coverage flags, padding
    size: vec4u, // width, height, plot, target peak in nits
    luma_gain: vec4f,
    direction_extent: vec4f,
    uv_x: vec4f,
    uv_y: vec4f,
    cone_deltas: mat2x3f,
    log_axes: mat2x2f,
}
@group(0) @binding(0)
var<storage, read> image: array<vec4f>;
@group(0) @binding(1)
var<uniform> p: Parameters;
@group(0) @binding(2)
var<storage, read_write> bins: array<atomic<u32>>;
// Vectorscope sample total, then per-column waveform sample totals.
@group(0) @binding(3)
var<storage, read_write> totals: array<atomic<u32>>;

fn bin(v: f32) -> u32 {
    return min(u32(max(v, 0.) * 256.), 255u);
}

fn add_vector(point: vec2f) {
    // Normalize by all admitted samples, even those outside the zoomed plot.
    atomicAdd(&totals[0], 1u);
    let uv = point / (2. * p.direction_extent.z) + .5;
    if all(uv >= vec2f(0.)) && all(uv <= vec2f(1.)) {
        atomicAdd(&bins[bin(1. - uv.y) * 256u + bin(uv.x)], 1u);
    }
}

fn add_scene_vector(ap1: vec3f) {
    let cones = ap1.ggg + p.cone_deltas * (ap1.rb - ap1.gg);
    let bits = bitcast<vec3u>(cones);
    if any(bits >= vec3u(0x7f800000u)) || !all(cones > vec3f(0.)) {
        return;
    }
    // Neutral lies exactly on a bin boundary. Reassociation on the GPU
    // can otherwise scatter equal-channel samples across adjacent bins.
    if all(ap1.rb == ap1.gg) {
        add_vector(vec2f(0.));
        return;
    }
    let logs = log(cones);
    add_vector(p.log_axes * (logs.xz - logs.yy));
}

@compute @workgroup_size(16, 16)
fn reduce(@builtin(global_invocation_id) id: vec3u) {
    if any(id.xy >= p.size.xy) {
        return;
    }
    let uv = (vec2f(id.xy) + .5) / vec2f(p.size.xy);
    let mapped = p.uv_x.xy + uv.x * p.uv_x.zw + uv.y * p.uv_y.xy;
    if any(mapped < vec2f(0.)) || any(mapped > vec2f(1.)) {
        return;
    }
    let source_size = p.source.xy;
    let xy = min(vec2u(mapped * vec2f(source_size)), source_size - vec2u(1));
    let pixel = attachment_pixel(image[xy.y * source_size.x + xy.x], p.source.z);
    if !(pixel.a > 0.) {
        return;
    }
    let rgb = pixel.rgb;
    if p.size.z == SCENE_VECTOR {
        add_scene_vector(rgb);
        return;
    }
    let peak = f32(p.size.w) / 100.;
    if !all(rgb >= vec3f(0.)) || !all(rgb <= vec3f(peak)) {
        return;
    }
    var channels = rgb / peak;
    if p.size.w == 100u {
        channels = select(
                1.055 * pow(rgb, vec3f(1. / 2.4)) - .055,
                12.92 * rgb,
                rgb <= vec3f(.0031308),
            );
    }
    let y = dot(p.luma_gain.xyz, channels);
    if p.size.z != WAVEFORM {
        let cb = (channels.b - y) / (2. * (1. - p.luma_gain.z));
        let cr = (channels.r - y) / (2. * (1. - p.luma_gain.x));
        let d = p.direction_extent.xy;
        add_vector(vec2f(dot(d, vec2f(cb, cr)), dot(vec2f(-d.y, d.x), vec2f(cb, cr))));
    } else {
        let column = bin((f32(id.x) + .5) / f32(p.size.x));
        atomicAdd(&totals[1u + column], 1u);
        let values = vec4f(channels, y);
        for(var c = 0u; c < 4u; c++) {
            atomicAdd(&bins[c * 65536u + bin(1. - values[c]) * 256u + column], 1u);
        }
    }
}

@group(0) @binding(4)
var<storage, read_write> trace: array<vec4f>;

@compute @workgroup_size(64)
fn clear(@builtin(global_invocation_id) id: vec3u) {
    atomicStore(&bins[id.x], 0u);
    if id.x < arrayLength(&totals) {
        atomicStore(&totals[id.x], 0u);
    }
}

@compute @workgroup_size(64)
fn resolve(@builtin(global_invocation_id) id: vec3u) {
    if p.size.z != WAVEFORM {
        let rgb = vector_trace(atomicLoad(&bins[id.x]), atomicLoad(&totals[0]), p.luma_gain.w);
        trace[id.x] = vec4f(max(vec3f(.025), rgb), 1.);
    } else {
        let total = atomicLoad(&totals[1u + id.x % 256u]);
        var waveform: vec4f;
        for(var c = 0u; c < 4u; c++) {
            waveform[c] = density(atomicLoad(&bins[c * 65536u + id.x]), total, 1000.);
        }
        trace[id.x] = waveform;
    }
}
