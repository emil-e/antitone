fn density(count: u32, total: u32, scale: f32) -> f32 {
    return clamp(log2(1. + f32(count) / max(f32(total), 1.) * scale) * .18, 0., 1.);
}

// The entire 1024² population can fall into one Balance bin. Only the
// colour estimate clips extreme casts: 2000 * 1024² fits a signed word.
const OPPONENT_SCALE = 500.;
// A waveform column spans at most four of 1024 sample columns. Even
// 4096 peak-white samples fit in an unsigned accumulator at this scale.
const LIGHT_SCALE = 524288.;

const BINS = 256u;
const PLANE = BINS * BINS;
// Zero lies on a bin boundary: colour the bins touching neutral with
// neutral itself instead of manufacturing a cast from their centres.
const HALF_BIN = 1. / f32(BINS);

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
    inverse_axes: mat2x2f,
    colour: mat3x3f, // normalized cones to AP1, or target to sRGB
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
    return min(u32(max(v, 0.) * f32(BINS)), BINS - 1u);
}

fn add_vector(point: vec2f) {
    // Normalize by all admitted samples, even those outside the zoomed plot.
    atomicAdd(&totals[0], 1u);
    let uv = point / (2. * p.direction_extent.z) + .5;
    if all(uv >= vec2f(0.)) && all(uv <= vec2f(1.)) {
        atomicAdd(&bins[bin(1. - uv.y) * BINS + bin(uv.x)], 1u);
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
            let i = c * PLANE + y * BINS + x;
            atomicAdd(&bins[i], 1u);
            let other = clamp(coordinates[1u - c], -4., 4.);
            let fixed = i32(round(other * OPPONENT_SCALE));
            atomicAdd(&bins[2u * PLANE + i], bitcast<u32>(fixed));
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
        // The luma trace loses the contributing pixels' hue. Average
        // linear light within each luma bin, not the encoded channels.
        let luma_bin = bin(1. - y) * BINS + column;
        let light = vec3u(round(rgb / peak * LIGHT_SCALE));
        for(var c = 0u; c < 3u; c++) {
            atomicAdd(&bins[(4u + c) * PLANE + luma_bin], light[c]);
        }
        let values = vec4f(channels, y);
        for(var c = 0u; c < 4u; c++) {
            atomicAdd(&bins[c * PLANE + bin(1. - values[c]) * BINS + column], 1u);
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

// Invert log axes at a known exposure. They recover L−M and S−M;
// centring the three logs gives the desired geometric mean.
fn scene_colour(point: vec2f, ev: f32) -> vec3f {
    let offsets = p.inverse_axes * point;
    let logs = vec3f(offsets.x, 0., offsets.y) - (offsets.x + offsets.y) / 3.;
    return p.colour * (exp(logs) * (p.balance.w * exp2(ev)));
}

fn display_colour(point: vec2f) -> vec3f {
    let d = p.direction_extent.xy;
    let cbcr = mat2x2f(
            d,
            vec2f(-d.y, d.x),
        ) * point;
    let w = p.luma_gain.xyz;
    let rb = 2. * cbcr.yx * (1. - w.rb);
    let delta = vec3f(rb.x, -dot(w.rb, rb) / w.g, rb.y);
    // Pick a representative brightness, shifting it only as far as
    // necessary to keep the measured chroma within the target cube.
    let lo = -min(delta.r, min(delta.g, delta.b));
    let hi = 1. - max(delta.r, max(delta.g, delta.b));
    let value = saturate(delta + max(lo, min(.5, hi)));
    var linear = value;
    if p.size.w == 100u {
        linear = select(
                pow((value + .055) / 1.055, vec3f(2.4)),
                value / 12.92,
                value <= vec3f(.04045),
            );
    }
    return saturate(p.colour * linear);
}

fn balance_bin(i: u32, axis: u32, position: vec2f, total: u32) -> vec4f {
    let count = atomicLoad(&bins[i]);
    if count == 0u {
        return vec4f(0.);
    }
    let sum = bitcast<i32>(atomicLoad(&bins[2u * PLANE + i]));
    var point: vec2f;
    point[axis] = select(position.y, 0., abs(position.y) == HALF_BIN) * p.balance[1u + axis];
    point[1u - axis] = f32(sum) / (OPPONENT_SCALE * f32(count));
    let rgb = scene_colour(point, position.x * p.balance.x);
    return vec4f(rgb, density(count, total, 30000.));
}

@compute @workgroup_size(64)
fn resolve(@builtin(global_invocation_id) id: vec3u) {
    let centre = (vec2f(f32(id.x % BINS), f32(id.x / BINS)) + .5) / f32(BINS);
    let position = (centre - .5) * vec2f(2., -2.);
    if p.size.z == BALANCE {
        let total = atomicLoad(&totals[0]);
        trace[id.x] = balance_bin(id.x, 0u, position, total);
        trace[PLANE + id.x] = balance_bin(PLANE + id.x, 1u, position, total);
    } else if p.size.z != WAVEFORM {
        let count = atomicLoad(&bins[id.x]);
        if count == 0u {
            trace[id.x] = vec4f(0.);
            return;
        }
        let neutral = all(abs(position) == vec2f(HALF_BIN));
        let point = select(position * p.direction_extent.z, vec2f(0.), neutral);
        var rgb: vec3f;
        if p.size.z == SCENE_VECTOR {
            rgb = scene_colour(point, 0.);
        } else {
            rgb = display_colour(point);
        }
        let gain = p.luma_gain.w;
        let intensity = density(count, atomicLoad(&totals[0]), 10000. * gain * gain);
        trace[id.x] = vec4f(rgb, intensity);
    } else {
        let total = atomicLoad(&totals[1u + id.x % BINS]);
        var waveform: vec4f;
        for(var c = 0u; c < 4u; c++) {
            waveform[c] = density(atomicLoad(&bins[c * PLANE + id.x]), total, 1000.);
        }
        trace[id.x] = waveform;
        let count = atomicLoad(&bins[3u * PLANE + id.x]);
        var sum: vec3f;
        for(var c = 0u; c < 3u; c++) {
            sum[c] = f32(atomicLoad(&bins[(4u + c) * PLANE + id.x]));
        }
        let rgb = p.colour * (sum / (LIGHT_SCALE * f32(max(1u, count))));
        trace[PLANE + id.x] = vec4f(saturate(rgb), waveform.a);
    }
}
