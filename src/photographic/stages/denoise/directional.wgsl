// The signal module supplies conditioning, a noise spectrum, coefficient power,
// and conversion back to a linear AP1 correction. Each invocation sees one signal.
struct Parameters {
    source: vec4i,
    output: vec4i,
    bounds: vec4i,
    blocks: vec4i,
    shape: vec4u, // aperture for reduced view grids
    window_parameters: vec4f, // pitch, direction relief and inverse weighted plane moment
    prior: vec4f,
}

@group(0) @binding(0)
var<uniform> p: Parameters;
@group(0) @binding(1)
var<storage, read_write> tables: array<vec4f>;
@group(0) @binding(2)
var<storage, read_write> a: array<vec2f>;
@group(0) @binding(3)
var<storage, read_write> b: array<vec2f>;
@group(0) @binding(4)
var<storage, read_write> state: array<vec4f>;
@group(0) @binding(5)
var<storage, read> source: array<vec4f>;
@group(0) @binding(6)
var<storage, read_write> correction: array<vec4f>;
@group(0) @binding(7)
var<storage, read_write> prepared: array<Prepared>;

const PI = 3.141592653589793;
const Y = vec3f(0.27222872, 0.67408177, 0.05368951);

var<workgroup> samples: array<vec2f, LANES>;
var<workgroup> sums_a: array<vec4f, LANES>;
var<workgroup> sums_b: array<vec4f, LANES>;

fn aperture() -> u32 {
    if FULL_APERTURE {
        return LANES;
    }
    return p.shape.x;
}

fn stored_columns() -> u32 {
    if PACKED {
        return LANES / 2u + 1u;
    }
    return aperture();
}

fn index_1d(id: vec3u, groups: vec3u) -> u32 {
    return id.x + id.y * groups.x * 64u;
}

fn point(k: u32, width: u32) -> vec2u {
    return vec2u(k % width, k / width);
}

fn block_index(g: vec2u) -> u32 {
    return g.x + g.y * u32(p.blocks.z);
}

fn block_origin(g: vec2u) -> vec2i {
    return p.blocks.xy + vec2i(g * (aperture() / 4u));
}

fn read_index(q: vec2i) -> u32 {
    let at =
        clamp(clamp(q, p.bounds.xy, p.bounds.zw - 1), p.source.xy, p.source.xy + p.source.zw - 1)
        - p.source.xy;
    return u32(at.x + at.y * p.source.z);
}

fn coord(v: vec2u) -> vec3f {
    return vec3f(1.0, (vec2f(v) + 0.5) / f32(aperture()) - 0.5);
}

fn window(v: vec2u) -> f32 {
    return tables[v.x].z * tables[v.y].z;
}

fn signed_bin(k: u32, n: u32) -> f32 {
    return f32(select(i32(k), i32(k) - i32(n), k >= n / 2u));
}

fn bell(v: f32) -> f32 {
    return exp(-0.5 * v * v);
}

@compute @workgroup_size(64)
fn table(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) wg: vec3u) {
    let k = index_1d(id, wg);
    let n = aperture();
    if k < n {
        let angle = -2.0 * PI * f32(k) / f32(n);
        tables[k] = vec4f(cos(angle), sin(angle), sin(PI * (f32(k) + 0.5) / f32(n)), 0.0);
    }
    if k < n * (n / 2u + 1u) {
        let f = vec2f(f32(k / n), signed_bin(k % n, n));
        let r2 = max(dot(f, f), 1e-20);
        let r = sqrt(r2);
        let angle = vec2f(f.x * f.x - f.y * f.y, 2.0 * f.x * f.y) / r2;
        let low = bell(log2(r / 3.0) / 0.44);
        let high = bell(log2(r / 8.0) / 0.44);
        tables[n + 2u * k] = vec4f(angle, low, high);
        tables[n + 2u * k + 1u] = vec4f(
                noise_prior(r / (f32(n) * p.window_parameters.x)),
                0.0,
                0.0,
            );
    }
}

fn root(k: u32, inverse: bool) -> vec2f {
    let w = tables[k % aperture()];
    return vec2f(w.x, select(w.y, -w.y, inverse));
}

fn cmul(x: vec2f, y: vec2f) -> vec2f {
    return vec2f(x.x * y.x - x.y * y.y, x.x * y.y + x.y * y.x);
}

fn conj(x: vec2f) -> vec2f {
    return vec2f(x.x, -x.y);
}

fn times_i(x: vec2f) -> vec2f {
    return vec2f(-x.y, x.x);
}

@compute @workgroup_size(64)
fn prepare(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) wg: vec3u) {
    let k = index_1d(id, wg);
    if k < u32(p.source.z * p.source.w) {
        prepared[k] = prepare_sample(source[k].rgb);
    }
}

fn reduce(lane: u32, second: bool) {
    workgroupBarrier();
    for(var hop = LANES / 2u; hop > 0u; hop /= 2u) {
        if lane < hop {
            sums_a[lane] += sums_a[lane + hop];
            if second {
                sums_b[lane] += sums_b[lane + hop];
            }
        }
        workgroupBarrier();
    }
}

@compute @workgroup_size(LANES)
fn fit(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let origin = block_origin(g.xy);
    let reference = components(prepared[read_index(origin + vec2i(i32(n / 2u)))]);
    var s = vec3f(0.0);
    var t = vec3f(0.0);
    for(var k = lane; k < n * n; k += LANES) {
        let q = point(k, n);
        let z = components(prepared[read_index(origin + vec2i(q))]) - reference;
        let w = window(q);
        let basis = w * w * coord(q);
        s += z.x * basis;
        if PAIRED {
            t += z.y * basis;
        }
    }
    sums_a[lane] = vec4f(s, 0.0);
    if PAIRED {
        sums_b[lane] = vec4f(t, 0.0);
    }
    reduce(lane, PAIRED);
    if lane == 0u {
        let i = block_index(g.xy) * STATE_ROWS;
        let weights = vec3f(4.0 / f32(n * n), p.window_parameters.zz);
        state[i] = vec4f(sums_a[0].xyz * weights, reference.x);
        if PAIRED {
            state[i + 1u] = vec4f(sums_b[0].xyz * weights, reference.y);
        }
    }
}

fn residual(q: vec2u, origin: vec2i, u: vec4f, v: vec4f) -> vec2f {
    let c = coord(q);
    let z = components(prepared[read_index(origin + vec2i(q))]) - vec2f(u.w, v.w);
    return (z - vec2f(dot(c, u.xyz), dot(c, v.xyz))) * window(q);
}

fn permutation(k: u32, len: u32) -> u32 {
    let bits = countTrailingZeros(len);
    let radix = 1u << bits;
    let odd = len / radix;
    return (k % odd) * radix + (reverseBits(k / odd) >> (32u - bits));
}

// Four-point butterflies combine pairs of radix-two stages. Finish with the
// remaining radix-two stage and the small odd factor on reduced view lattices.
fn fft(slot: u32, k: u32, len: u32, inverse: bool, valid: bool) -> vec2f {
    let n = aperture();
    let radix = 1u << countTrailingZeros(len);
    let odd = len / radix;
    let subline = (k / radix) * radix;
    let j = k % radix;
    let at = slot + subline;
    var span = 1u;
    for(; span * 4u <= radix; span *= 4u) {
        if valid && j < radix / 4u {
            let q = j % span;
            let i = at + (j / span) * 4u * span + q;
            let w = root(q * (n / (2u * span)), inverse);
            let t = root(q * (n / (4u * span)), inverse);
            let c0 = samples[i];
            let c1 = cmul(w, samples[i + span]);
            let c2 = samples[i + span * 2u];
            let c3 = cmul(w, samples[i + span * 3u]);
            let even = cmul(t, c2 + c3);
            let odd_part = times_i(cmul(t, c2 - c3));
            let im = select(-odd_part, odd_part, inverse);
            samples[i] = (c0 + c1) + even;
            samples[i + span] = (c0 - c1) + im;
            samples[i + span * 2u] = (c0 + c1) - even;
            samples[i + span * 3u] = (c0 - c1) - im;
        }
        workgroupBarrier();
    }
    if span < radix {
        if valid && j < span {
            let i = at + j;
            let x = samples[i];
            let y = cmul(samples[i + span], root(j * (n / (2u * span)), inverse));
            samples[i] = x + y;
            samples[i + span] = x - y;
        }
        workgroupBarrier();
    }
    var total = vec2f(0.0);
    if valid {
        total = samples[slot + j];
        for(var m = 1u; m < odd; m++) {
            total += cmul(samples[slot + m * radix + j], root(m * k * (n / len), inverse));
        }
    }
    return total;
}

struct Line {
    base: u32,
    line: u32,
    k: u32,
    slot: u32,
    valid: bool,
}

fn lane_for(g: vec3u, lane: u32, len: u32, lines: u32) -> Line {
    let lanes = LANES / len;
    let local_line = lane / len;
    let line = g.z * lanes + local_line;
    let base = block_index(g.xy) * aperture() * stored_columns();
    return Line(base, line, lane % len, local_line * len, local_line < lanes && line < lines);
}

@compute @workgroup_size(LANES)
fn forward_rows(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let len = select(n, n / 2u, PACKED);
    let l = lane_for(g, lane, len, n);
    if l.valid {
        let q = vec2u(select(l.k, 2u * l.k, PACKED), l.line);
        let origin = block_origin(g.xy);
        let i = STATE_ROWS * block_index(g.xy);
        let u = state[i];
        var v = vec4f(0.0);
        if PAIRED {
            v = state[i + 1u];
        }
        var pair = residual(q, origin, u, v);
        if PACKED {
            pair.y = residual(q + vec2u(1u, 0u), origin, u, v).x;
        }
        samples[l.slot + permutation(l.k, len)] = pair;
    }
    workgroupBarrier();
    let value = fft(l.slot, l.k, len, false, l.valid);
    if l.valid {
        let at = l.base + l.k * n + l.line;
        if !PACKED {
            b[at] = value;
        } else if l.k == 0u {
            b[at] = vec2f(value.x + value.y, 0.0);
            b[at + len * n] = vec2f(value.x - value.y, 0.0);
        } else {
            // Recover the missing half of the real-row transform from the
            // even/odd packing. This path has no odd FFT factor.
            let partner = conj(samples[l.slot + len - l.k]);
            b[at] = 0.5 * (value + partner)
                + cmul(root(l.k, false), -0.5 * times_i(value - partner));
        }
    }
}

@compute @workgroup_size(LANES)
fn forward_columns(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let l = lane_for(g, lane, n, stored_columns());
    let at = l.base + l.line * n + l.k;
    if l.valid {
        samples[l.slot + permutation(l.k, n)] = b[at];
    }
    workgroupBarrier();
    let value = fft(l.slot, l.k, n, false, l.valid);
    if l.valid {
        a[at] = value;
    }
}

fn canonical(xy: vec2u, n: u32) -> u32 {
    if xy.x <= n / 2u {
        return xy.x * n + xy.y;
    }
    return (n - xy.x) * n + ((n - xy.y) % n);
}

@compute @workgroup_size(LANES)
fn directions(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let block = block_index(g.xy);
    let base = block * stored_columns() * n;
    var low = vec3f(0.0);
    var high = vec3f(0.0);
    for(var k = lane; k < (n / 2u + 1u) * n; k += LANES) {
        let xy = vec2u(k / n, k % n);
        let m = tables[n + 2u * k];
        // Each interior column stands for both members of a conjugate pair.
        let w = select(2.0, 1.0, xy.x == 0u || xy.x == n / 2u);
        let vote = vec3f(m.xy, 1.0) * w * observed_power(base, xy, a[base + k]);
        low += m.z * vote;
        high += m.w * vote;
    }
    sums_a[lane] = vec4f(low, 0.0);
    sums_b[lane] = vec4f(high, 0.0);
    reduce(lane, true);
    if lane == 0u {
        let lo = sums_a[0].xy / max(sums_a[0].z, 1e-12);
        let hi = sums_b[0].xy / max(sums_b[0].z, 1e-12);
        let l = length(lo);
        let h = length(hi);
        let agree = max(0.0, dot(lo, hi) / max(l * h, 1e-14));
        let confidence =
            p.window_parameters.y * smoothstep(0.12, 0.48, l) * smoothstep(0.04, 0.23, h) * agree;
        let axis = (lo + hi) / max(length(lo + hi), 1e-7);
        state[STATE_ROWS * block] = vec4f(axis, confidence, 0.0);
    }
}

fn rejection(f: u32, observed: f32, guard: vec4f) -> f32 {
    let projection = max(0.0, dot(guard.xy, tables[f].xy));
    let prior = tables[f + 1u].xy;
    let expected = prior.x + prior.y * (1.0 - guard.z * projection * projection);
    return min(1.0, expected / max(1e-20, observed));
}

@compute @workgroup_size(LANES)
fn inverse_columns(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let l = lane_for(g, lane, n, stored_columns());
    let at = l.base + l.line * n + l.k;
    if l.valid {
        let z = a[at];
        let xy = vec2u(l.line, l.k);
        let f = n + 2u * canonical(xy, n);
        var guard = vec4f(0.0);
        if p.window_parameters.y > 0.0 {
            guard = state[STATE_ROWS * block_index(g.xy)];
        }
        let observed = observed_power(l.base, xy, z);
        var remove = rejection(f, observed, guard);
        // A real inverse projects out the antisymmetric part at horizontal
        // Nyquist. Do so explicitly for paired real signals to avoid cross-talk.
        if PAIRED && xy.x == n / 2u {
            let other = n + 2u * canonical(vec2u(xy.x, (n - xy.y) % n), n);
            remove = 0.5 * (remove + rejection(other, observed, guard));
        }
        samples[l.slot + permutation(l.k, n)] = z * remove;
    }
    workgroupBarrier();
    let value = fft(l.slot, l.k, n, true, l.valid);
    if l.valid {
        b[at] = value;
    }
}

@compute @workgroup_size(LANES)
fn inverse_rows(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let len = select(n, n / 2u, PACKED);
    let l = lane_for(g, lane, len, n);
    if l.valid {
        var u = b[l.base + l.k * n + l.line];
        if PACKED {
            var v = conj(b[l.base + (len - l.k) * n + l.line]);
            // At k=0 the pair contains the self-conjugate DC and Nyquist bins.
            if l.k == 0u {
                u.y = 0.0;
                v.y = 0.0;
            }
            u = 0.5 * (u + v) + times_i(cmul(root(l.k, true), 0.5 * (u - v)));
        }
        samples[l.slot + permutation(l.k, len)] = u;
    }
    workgroupBarrier();
    let value = fft(l.slot, l.k, len, true, l.valid);
    if l.valid {
        let k = select(l.k, 2u * l.k, PACKED);
        var weights = vec2f(window(vec2u(k, l.line)));
        if PACKED {
            weights.y = window(vec2u(k + 1u, l.line));
        }
        a[l.base + l.line * len + l.k] = value * weights / f32(n * len);
    }
}

@compute @workgroup_size(64)
fn overlap(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let k = index_1d(id, groups);
    let size = vec2u(p.output.zw);
    if k >= size.x * size.y {
        return;
    }
    let n = aperture();
    let hop = n / 4u;
    let pixel = p.output.xy + vec2i(point(k, size.x));
    let off = vec2u(pixel - p.blocks.xy);
    let last = off / hop;
    var total = vec2f(0.0);
    for(var y = 0u; y < 4u; y++) {
        for(var x = 0u; x < 4u; x++) {
            let block = last - vec2u(x, y);
            let v = off - block * hop;
            let base = block_index(block) * stored_columns() * n;
            if PACKED {
                let pair = a[base + v.y * (n / 2u) + v.x / 2u];
                total.x += pair[v.x & 1u];
            } else {
                total += a[base + v.y * n + v.x];
            }
        }
    }
    // Squared sine tapers sum to four at this overlap in two dimensions.
    correction[k] = uncondition(read_index(pixel), -0.25 * total);
}
