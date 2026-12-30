fn density(count: u32, total: u32, scale: f32) -> f32 {
    return clamp(log2(1. + f32(count) / max(f32(total), 1.) * scale) * .18, 0., 1.);
}

fn vector_trace(count: u32, total: u32, gain: f32) -> vec3f {
    // Amplification shrinks chroma bin area by gain²; display density, not bin occupancy.
    return vec3f(.93, .96, 1.) * density(count, total, 10000. * gain * gain);
}

const WAVEFORM = 0u;
const SCENE_VECTOR = 2u;
const BALANCE = 3u;

struct Parameters {
    source: vec4u, // width, height, coverage flags, padding
    size: vec4u, // width, height, plot, target peak in nits
    luma_gain: vec4f,
    direction_extent: vec4f,
    uv_x: vec4f,
    uv_y: vec4f,
    cone_deltas: mat2x3f,
    log_axes: mat2x2f,
    balance: vec4f, // EV, Warmth and Tint half-extents, middle grey
}
@group(0) @binding(0)
var<storage, read> image: array<vec4f>;
@group(0) @binding(1)
var<uniform> p: Parameters;
@group(0) @binding(2)
var<storage, read_write> bins: array<atomic<u32>>;
// Global sample total for vectors and Balance, then per-column waveform totals.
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

fn add_balance(logs: vec3f, coordinates: vec2f) {
    // All usable samples normalize both planes, even if neither point is visible.
    atomicAdd(&totals[0], 1u);
    let relative = logs - vec3f(log(p.balance.w));
    let ev = (relative.x + relative.y + relative.z) / (3. * log(2.));
    if abs(ev) > p.balance.x {
        return;
    }
    let x = bin(.5 + .5 * ev / p.balance.x);
    let axes = coordinates / p.balance.yz;
    for(var c = 0u; c < 2u; c++) {
        if abs(axes[c]) <= 1. {
            let y = bin(.5 - .5 * axes[c]);
            atomicAdd(&bins[c * 65536u + y * 256u + x], 1u);
        }
    }
}

fn add_scene(ap1: vec3f) {
    let cones = ap1.ggg + p.cone_deltas * (ap1.rb - ap1.gg);
    let bits = bitcast<vec3u>(cones);
    if any(bits >= vec3u(0x7f800000u)) || !all(cones > vec3f(0.)) {
        return;
    }
    let logs = log(cones);
    // Neutral lies exactly on a bin boundary. Reassociation on the GPU
    // can otherwise scatter equal-channel samples across adjacent bins.
    var coordinates = vec2f(0.);
    if any(ap1.rb != ap1.gg) {
        coordinates = p.log_axes * (logs.xz - logs.yy);
    }
    if p.size.z == BALANCE {
        add_balance(logs, coordinates);
    } else {
        add_vector(coordinates);
    }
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
    if p.size.z == SCENE_VECTOR || p.size.z == BALANCE {
        add_scene(rgb);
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
    if p.size.z == BALANCE {
        let total = atomicLoad(&totals[0]);
        let warmth = density(atomicLoad(&bins[id.x]), total, 30000.);
        let tint = density(atomicLoad(&bins[65536u + id.x]), total, 30000.);
        trace[id.x] = vec4f(warmth, tint, 0., 0.);
    } else if p.size.z != WAVEFORM {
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
