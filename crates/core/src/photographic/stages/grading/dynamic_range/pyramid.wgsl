struct Window {
    origin: vec2i,
    size: vec2u,
}

struct Band {
    fine: Window,
    coarse: Window,
    output: Window,
    parent: Window,
    level: u32,
    last: u32,
    weight: f32,
    planes: u32,
    luminance: vec3f,
    width: f32,
}

@group(0) @binding(0)
var<uniform> band: Band;
@group(0) @binding(1)
var<storage, read> pixels: array<vec4f>;
@group(0) @binding(2)
var<storage, read> guide: array<f32>;
@group(0) @binding(3)
var<storage, read> bank: array<vec2u>;

@group(0) @binding(4)
var<storage, read_write> next_guide: array<f32>;
@group(0) @binding(5)
var<storage, read_write> next_bank: array<vec2u>;

@group(0) @binding(6)
var<storage, read> coarse_bank: array<vec2u>;
@group(0) @binding(7)
var<storage, read> parent: array<vec2f>;
@group(0) @binding(8)
var<storage, read_write> response: array<vec2f>;
@group(0) @binding(9)
var<storage, read_write> fields: array<vec4f>;

const FIRST_EV = -8.0;
const STEP_EV = 0.5;
const LANES = vec4f(0, 1, 2, 3);

fn stops(i: u32) -> f32 {
    if band.level != 0u {
        return guide[i];
    }
    // Clamp luminance, not individual AP1 channels. Keep the ACEScc toe and
    // subtract the grey coordinate after taking logs to avoid HDR overflow.
    let y = max(dot(pixels[i].rgb, band.luminance), 0.0);
    let toe = 0.5 * (y + 0.000030517578125);
    return log2(max(y, toe)) - log2(0.18);
}

fn references(first: u32) -> vec4f {
    return FIRST_EV + (f32(first) + LANES) * STEP_EV;
}

fn remap(x: f32, refs: vec4f) -> vec4f {
    let d = x - refs;
    // Gaussian range weight, sigma = 0.55 stops.
    return d * exp2(-2.3846199023 * d * d);
}

fn pack(values: vec4f) -> vec2u {
    return vec2u(pack2x16float(values.xy), pack2x16float(values.zw));
}

fn unpack(values: vec2u) -> vec4f {
    return vec4f(unpack2x16float(values.x), unpack2x16float(values.y));
}

fn sample(at: vec2u, plane: u32, refs: vec4f) -> vec4f {
    let size = band.fine.size;
    let i = at.y * size.x + at.x;
    if plane == band.planes {
        return vec4f(stops(i));
    }
    if band.level == 0u {
        return remap(stops(i), refs);
    }
    return unpack(bank[i + plane * size.x * size.y]);
}

fn store(at: vec2u, plane: u32, value: vec4f) {
    let size = band.coarse.size;
    if any(at >= size) {
        return;
    }
    let i = at.y * size.x + at.x;
    if plane == band.planes {
        next_guide[i] = value.x;
    } else {
        next_bank[i + plane * size.x * size.y] = pack(value);
    }
}

fn gaussian(a: vec4f, b: vec4f, c: vec4f, d: vec4f, e: vec4f) -> vec4f {
    return ((a + e) + 4.0 * (b + d) + 6.0 * c) * 0.0625;
}

fn edge(position: i32, size: u32) -> u32 {
    return u32(clamp(position, 0, i32(size) - 1));
}

@compute @workgroup_size(16, 8)
fn downsample(@builtin(global_invocation_id) id: vec3u) {
    let at = id.xy * 2u;
    if any(at >= band.coarse.size) {
        return;
    }
    let refs = references(id.z * 4u);
    let base = (vec2i(at) + band.coarse.origin) * 2 - band.fine.origin - 2;
    let width = band.fine.size.x;
    let x0 = edge(base.x, width);
    let x1 = edge(base.x + 1, width);
    let x2 = edge(base.x + 2, width);
    let x3 = edge(base.x + 3, width);
    let x4 = edge(base.x + 4, width);
    let x5 = edge(base.x + 5, width);
    let x6 = edge(base.x + 6, width);

    // Reuse the middle three taps of each row for both horizontal reductions.
    var top_left = vec4f(0);
    var top_right = vec4f(0);
    var bottom_left = vec4f(0);
    var bottom_right = vec4f(0);
    const weights = array(0.0625, 0.25, 0.375, 0.25, 0.0625, 0.0, 0.0);
    for(var row = 0; row < 7; row++) {
        let y = edge(base.y + row, band.fine.size.y);
        let a = sample(vec2u(x0, y), id.z, refs);
        let b = sample(vec2u(x1, y), id.z, refs);
        let c = sample(vec2u(x2, y), id.z, refs);
        let d = sample(vec2u(x3, y), id.z, refs);
        let e = sample(vec2u(x4, y), id.z, refs);
        let f = sample(vec2u(x5, y), id.z, refs);
        let g = sample(vec2u(x6, y), id.z, refs);
        let left = gaussian(a, b, c, d, e);
        let right = gaussian(c, d, e, f, g);
        top_left += left * weights[row];
        top_right += right * weights[row];
        bottom_left += left * weights[6 - row];
        bottom_right += right * weights[6 - row];
    }
    store(at, id.z, top_left);
    store(at + vec2u(1, 0), id.z, top_right);
    store(at + vec2u(0, 1), id.z, bottom_left);
    store(at + vec2u(1, 1), id.z, bottom_right);
}

fn index(position: vec2i, window: Window) -> u32 {
    let local = vec2u(clamp(position - window.origin, vec2i(0), vec2i(window.size) - 1));
    return local.y * window.size.x + local.x;
}

// Catmull-Rom interpolation with zero response outside the reference bank.
// Evaluate at the actual four loaded nodes, even when the load is edge-clamped.
fn cubic(offset: vec4f) -> vec4f {
    let d = abs(offset);
    let inner = 1.0 - d * d * (2.5 - 1.5 * d);
    let tail = max(2.0 - d, vec4f(0));
    let outer = -0.5 * (d - 1.0) * tail * tail;
    return select(outer, inner, d < vec4f(1));
}

fn gather(a: vec2u, b: vec2u, lane: u32) -> vec4f {
    let left = unpack(a);
    let right = unpack(b);
    switch lane {
        case 1u { return vec4f(left.yzw, right.x); }
        case 2u { return vec4f(left.zw, right.xy); }
        case 3u { return vec4f(left.w, right.xyz); }
        default { return left; }
    }
}

fn expansion(position: i32) -> vec3f {
    return select(vec3f(0.125, 0.75, 0.125), vec3f(0, 0.5, 0.5), (position & 1) != 0);
}

fn side(x: f32, amount: f32) -> vec2f {
    return select(vec2f(0, amount), vec2f(amount, 0), x < 0.0);
}

@compute @workgroup_size(16, 8)
fn reconstruct(@builtin(global_invocation_id) id: vec3u) {
    if any(id.xy >= band.output.size) {
        return;
    }
    let pos = band.output.origin + vec2i(id.xy);
    let i = index(pos, band.fine);
    let x = stops(i);
    let coordinate = (x - FIRST_EV) / STEP_EV;
    let first = u32(clamp(floor(coordinate) - 1.0, 0.0, f32(band.planes * 4u - 4u)));
    let weights = cubic(coordinate - (f32(first) + LANES));
    let plane = first / 4u;
    let next = min(plane + 1u, band.planes - 1u);
    let lane = first % 4u;

    var current = 0.0;
    if band.level == 0u {
        current = dot(remap(x, references(first)), weights);
    } else {
        let cells = band.fine.size.x * band.fine.size.y;
        let values = gather(bank[i + plane * cells], bank[i + next * cells], lane);
        current = dot(values, weights);
    }

    // Expand the accumulated response and the selected remap with the same phase.
    let cells = band.coarse.size.x * band.coarse.size.y;
    let kx = expansion(pos.x);
    let ky = expansion(pos.y);
    var up = vec3f(0);
    for(var y = 0; y < 3; y++) {
        for(var x_offset = 0; x_offset < 3; x_offset++) {
            let at = pos / 2 + vec2i(x_offset, y) - 1;
            let j = index(at, band.coarse);
            let values = gather(
                    coarse_bank[j + plane * cells],
                    coarse_bank[j + next * cells],
                    lane,
                );
            var prior = vec2f(0);
            if band.last == 0u {
                prior = parent[index(at, band.parent)];
            }
            up += vec3f(prior, dot(values, weights)) * (kx[x_offset] * ky[y]);
        }
    }

    // The local Laplacian restores the detail removed by the base curve.
    // Its coefficient is the magnitude of the curve's derivative in stops.
    let width2 = band.width * band.width;
    let r = inverseSqrt(x * x + width2);
    let t = abs(x) * r;
    let slope = 6.0 * width2 * t * (1.0 - t) * r * r * r;
    let detail = up.xy + side(x, (current - up.z) * slope * band.weight);
    let out = id.y * band.output.size.x + id.x;
    if band.level == 0u {
        // A neighbouring band can straddle grey. Keep the centre's control
        // and direction, and retain its distance for strength-dependent compression.
        let base = t * t * (3.0 - 2.0 * t);
        let unit = base + select(-detail.y, detail.x, x < 0.0);
        fields[out] = vec4f(side(x, unit), x, 1);
    } else {
        response[out] = detail;
    }
}
