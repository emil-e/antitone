// Process one real signal at a time: conditioned luminance, then relative
// red and blue. The FFT matrices are reused for every window batch. Only the
// luminance detail guard and overlap-added deltas survive between signals.
struct Parameters {
    source: vec4i,
    output: vec4i,
    bounds: vec4i,
    blocks: vec4i,
    shape: vec4u, // shared frequency radius, current channel, channel count
    window_parameters: vec4f, // spectrum stretch, unused, inverse weighted plane moment
}

@group(0) @binding(0)
var<uniform> p: Parameters;
@group(0) @binding(1)
var<storage, read_write> tables: array<vec4f>;
@group(0) @binding(2)
var<storage, read_write> a: array<vec2f>;
@group(0) @binding(3)
var<storage, read_write> b: array<vec2f>;

struct Window {
    model: vec4f,
    fine: f32,
}

@group(0) @binding(4)
var<storage, read_write> state: array<Window>;
@group(0) @binding(5)
var<storage, read> source: array<vec4f>;
@group(0) @binding(6)
var<storage, read_write> correction: array<vec4f>;
@group(0) @binding(7)
var<storage, read_write> prepared: array<f32>;
@group(0) @binding(8)
var<storage, read_write> protection: array<f32>;
@group(0) @binding(9)
var<storage, read_write> deltas: array<f32>;

const PI = 3.141592653589793;

var<workgroup> samples: array<vec2f, LANES>;
var<workgroup> sums_a: array<vec4f, LANES>;
var<workgroup> sums_b: array<vec4f, LANES>;

fn aperture() -> u32 {
    return N;
}

fn stored_columns() -> u32 {
    return N / 2u + 1u;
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

// Keep checkerboard parity relative to the image, not the current tile.
fn parity(row: u32) -> u32 {
    let first = (p.blocks.xy - p.bounds.xy) / i32(N / 4u);
    return (u32(first.x + first.y) + row) & 1u;
}

fn block_origin(g: vec2u) -> vec2i {
    let cell = vec2u(2u * g.x + parity(g.y), g.y);
    return p.blocks.xy + vec2i(cell * (N / 4u));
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

@compute @workgroup_size(64)
fn table(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) wg: vec3u) {
    let k = index_1d(id, wg);
    let n = aperture();
    if k < n {
        let angle = -2.0 * PI * f32(k) / f32(n);
        tables[k] = vec4f(cos(angle), sin(angle), sin(PI * (f32(k) + 0.5) / f32(n)), 0.0);
    }
    if k < n * (n / 2u + 1u) {
        let frequency = vec2f(f32(k / n), signed_bin(k % n, n));
        let r = length(frequency);

        // r counts cycles in the same photographic neighbourhood at every
        // scale. On small grids move the bands inside the available spectrum.
        let channel = p.shape.y;
        let bin = r * max(1.0, 64.0 / f32(n));
        let sensor = r * 128.0 / f32(n);
        let corner = vec3f(9.0, 12.0, 10.0)[channel];
        let slope = vec3f(1.0, 1.7, 1.72)[channel];
        let f = r * p.window_parameters.x / corner;
        let inverse_power = pow(1.0 + f * f, slope);
        // In the widest windows the regular band includes too much foliage
        // and misses fine grain. Measure farther out without moving the guard.
        let anchor = select(bin, 0.60 * bin, n == 256u);
        let fine_bin = select(bin, sensor, n == 256u);

        // Positive weights apply the fitted slope to coarser bins. The
        // negative side interpolates towards a separate fine-grain estimate.
        let tilt = clamp(log2(22.0 / max(1.0, anchor)), 0.0, 1.85) - smoothstep(22.0, 35.0, anchor);
        let broad = clamp((27.0 - bin) / 17.0, 0.0, 1.0);
        let shoulder = smoothstep(5.0, 10.0, anchor) * (1.0 - smoothstep(16.0, 22.0, anchor));
        let weights = vec4f(
                select(0.0, 1.0, anchor > 18.0 && anchor < 26.0)
                - select(0.0, 1.0, fine_bin > 29.44 && fine_bin < 55.04 && sensor < 55.04),
                select(0.0, 1.0, anchor >= 10.0 && anchor < 16.0),
                select(0.0, 1.0, bin >= 3.0 && bin < 9.0),
                select(0.0, 1.0, sensor > 55.04),
            );
        tables[n + 2u * k] = vec4f(inverse_power, tilt, broad, shoulder);
        tables[n + 2u * k + 1u] = weights;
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

fn condition(y: f32) -> f32 {
    let scale = CONDITIONING_SCALE;
    let magnitude = abs(y);
    if magnitude > 1e8 * scale {
        return sign(y) * (log(magnitude) - log(scale * 0.5));
    }
    return sign(y) * asinh(magnitude / scale);
}

fn linear_change(y: f32, delta: f32) -> f32 {
    let scale = CONDITIONING_SCALE;
    if delta == 0.0 {
        return 0.0;
    }
    // The sinh difference identity avoids subtracting two nearly equal linear values.
    if abs(delta) < 1.0 {
        let magnitude = max(abs(y), scale);
        let scaled = vec2f(y, scale) / magnitude;
        let mid = 0.5 * delta;
        return magnitude * (2.0 * sinh(mid) * (length(scaled) * cosh(mid) + scaled.x * sinh(mid)));
    }
    let after = condition(y) + delta;
    let m = abs(after);
    if m > 12.0 {
        return sign(after) * exp(m + log(scale * 0.5)) - y;
    }
    return sign(after) * scale * sinh(m) - y;
}

@compute @workgroup_size(64)
fn prepare(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let k = index_1d(id, groups);
    if k >= u32(p.source.z * p.source.w) {
        return;
    }
    let rgb = source[k].rgb;
    let y = dot(Y, rgb);
    if p.shape.y == 0u {
        prepared[k] = condition(y);
    } else {
        let component = select(rgb.r, rgb.b, p.shape.y == 2u);
        prepared[k] = (component - y) / magnitude(y);
    }
}

fn reduce(lane: u32, second: bool) {
    workgroupBarrier();
    for(var hop = LANES / 2u; hop > 0u; hop /= 2u) {
        if lane < hop {
            sums_a[lane] += sums_a[lane + hop];
            if second {
                sums_b[lane] += sums_b[lane + hop];
                samples[lane] += samples[lane + hop];
            }
        }
        workgroupBarrier();
    }
}

@compute @workgroup_size(LANES)
fn fit(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let origin = block_origin(g.xy);
    let reference = prepared[read_index(origin + vec2i(i32(n / 2u)))];
    var sum = vec3f(0.0);
    for(var k = lane; k < n * n; k += LANES) {
        let q = point(k, n);
        let v = prepared[read_index(origin + vec2i(q))] - reference;
        let w = window(q);
        sum += v * w * w * coord(q);
    }
    sums_a[lane] = vec4f(sum, 0.0);
    reduce(lane, false);
    if lane == 0u {
        let weights = vec3f(4.0 / f32(n * n), p.window_parameters.zz);
        state[block_index(g.xy)].model = vec4f(sums_a[0].xyz * weights, reference);
    }
}

fn residual(q: vec2u, origin: vec2i, plane: vec4f) -> f32 {
    let z = prepared[read_index(origin + vec2i(q))] - plane.w;
    return (z - dot(coord(q), plane.xyz)) * window(q);
}

fn permutation(k: u32, len: u32) -> u32 {
    let bits = countTrailingZeros(len);
    let radix = 1u << bits;
    let odd = len / radix;
    return (k % odd) * radix + (reverseBits(k / odd) >> (32u - bits));
}

// Four-point butterflies combine pairs of radix-two stages. Finish with the
// remaining radix-two stage and the optional factor of three.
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
    let len = n / 2u;
    let l = lane_for(g, lane, len, n);
    if l.valid {
        let q = vec2u(2u * l.k, l.line);
        let origin = block_origin(g.xy);
        let plane = state[block_index(g.xy)].model;
        let pair = vec2f(residual(q, origin, plane), residual(q + vec2u(1u, 0u), origin, plane));
        samples[l.slot + permutation(l.k, len)] = pair;
    }
    workgroupBarrier();
    let value = fft(l.slot, l.k, len, false, l.valid);
    // The final radix-three sum lives in registers. Publish it for the
    // conjugate partner before unpacking the two real samples.
    if N % 3u == 0u {
        workgroupBarrier();
        if l.valid {
            samples[l.slot + l.k] = value;
        }
        workgroupBarrier();
    }
    if l.valid {
        let at = l.base + l.k * n + l.line;
        if l.k == 0u {
            b[at] = vec2f(value.x + value.y, 0.0);
            b[at + len * n] = vec2f(value.x - value.y, 0.0);
        } else {
            // Recover the missing half of the real-row transform from the
            // even/odd packing.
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
fn estimate(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let block = block_index(g.xy);
    let base = block * stored_columns() * n;
    var sum = vec4f(0.0);
    var count = vec4f(0.0);
    var fine = vec2f(0.0);
    for(var k = lane; k < (n / 2u + 1u) * n; k += LANES) {
        let x = k / n;
        let z = a[base + k];
        let t = tables[n + 2u * k];
        var weight = tables[n + 2u * k + 1u] * select(2.0, 1.0, x == 0u || x == n / 2u);
        // The outer ring estimates an unshaped noise floor. Without it a
        // spatial impulse has more high-frequency power than the film model
        // allows and the surviving frequencies ring around the speck.
        let power = dot(z, z);
        let log_power = log2(max(vec4f(1.e-14), vec4f(vec3f(power * t.x), power)));
        fine += max(0.0, -weight.x) * vec2f(log_power.x, 1.0);
        weight.x = max(0.0, weight.x);
        sum += weight * log_power;
        count += weight;
    }
    sums_a[lane] = sum;
    sums_b[lane] = count;
    samples[lane] = fine;
    reduce(lane, true);
    if lane == 0u {
        // For exponentially distributed bin power, mean(log power) is
        // log(mean power) minus Euler's constant. Strong peaks have little leverage.
        let energy = sums_a[0] / sums_b[0] + vec4f(0.832746177);
        let measured = energy.y - energy.x;
        let tilt = clamp(measured, log2(.65), log2(1.22));
        var shoulder = 0.0;
        if p.shape.y == 0u {
            // Excess broad luminance power protects structure in all channels.
            let excess = exp2(energy.z - energy.x - min(tilt * 1.85, tilt));
            protection[block] = clamp((excess - 1.25) / 1.4, 0.0, 1.0);

            // Coarse grain over finer scanner noise can exceed the slope
            // limit in the middle band alone. Fit up to one more stop of
            // power there without extrapolating it into broader detail.
            let confidence = 1.0 - smoothstep(1.1, 1.85, excess);
            shoulder = confidence * clamp(measured - tilt, 0.0, 1.0);
        }
        state[block].model = vec4f(exp2(-energy.x), tilt, exp2(-energy.w), shoulder);
        // Never project extra fine-grain energy back into broader detail.
        // On grids without a fine band the common estimate stands alone.
        let high = samples[0].x / max(1.0, samples[0].y) + 0.832746177;
        state[block].fine = clamp(high - energy.x, 0.0, 2.0)
            * smoothstep(0.0, 1400.0, samples[0].y);
    }
}

// Pool capped power in a 7 by 7 frequency neighbourhood. Reuse the
// transform's spare matrix between the horizontal and vertical sums.
fn nearby(slot: u32, k: u32, n: u32) -> f32 {
    var total = 0.0;
    for(var i = 0u; i < 7u; i++) {
        total += samples[slot + (k + i + n - 3u) % n].y;
    }
    return total / 7.0;
}

@compute @workgroup_size(LANES)
fn pool(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let l = lane_for(g, lane, n, n);
    let block = block_index(g.xy);
    var ratio = 0.0;
    if l.valid {
        let k = canonical(vec2u(l.k, l.line), n);
        let z = a[l.base + k];
        let t = tables[n + 2u * k];
        let stats = state[block].model;
        let slope = min(stats.y * max(0.0, t.y), max(0.0, stats.y));
        let adjustment = slope + stats.w * t.w + state[block].fine * max(0.0, -t.y);
        ratio = dot(z, z) * min(stats.z, t.x * stats.x * exp2(-adjustment));
        if p.shape.y == 0u {
            ratio *= 1.0 + 1.25 * protection[block] * t.z;
        }
        samples[l.slot + l.k] = vec2f(ratio, min(10.0, ratio));
    }
    workgroupBarrier();
    if l.valid && l.k < stored_columns() {
        b[l.base + l.k * n + l.line] = vec2f(ratio, nearby(l.slot, l.k, n));
    }
}

@compute @workgroup_size(LANES)
fn inverse_columns(@builtin(workgroup_id) g: vec3u, @builtin(local_invocation_index) lane: u32) {
    let n = aperture();
    let l = lane_for(g, lane, n, stored_columns());
    let at = l.base + l.line * n + l.k;
    var ratio = 0.0;
    if l.valid {
        let v = b[at];
        ratio = v.x;
        samples[l.slot + l.k] = v;
    }
    workgroupBarrier();
    var remove = 0.0;
    if l.valid {
        // Wiener rejection is noise power / observed power. Allow some
        // scatter around the noise floor, but protect narrow peaks even
        // when their neighbours contain only grain.
        var local = nearby(l.slot, l.k, n);
        // A bright edge can justify protecting matching colour structure,
        // not every chroma frequency anywhere in the same window.
        let radius = p.shape.x;
        let row = (l.k + radius - 1u) % n;
        if p.shape.z == 3u && l.line < radius && row < 2u * radius - 1u {
            let block = block_index(g.xy);
            let ix = u32(p.blocks.z * p.blocks.w) + (block * radius + l.line) * (2u * radius - 1u)
                + row;
            if p.shape.y == 0u {
                protection[ix] = smoothstep(3.0, 12.0, ratio);
            } else {
                let broad = tables[n + 2u * (l.line * n + l.k)].z;
                let evidence = max(protection[ix], smoothstep(2.0, 6.0, ratio));
                let factor = 1.0 + 1.25 * protection[block] * broad * evidence;
                local *= factor;
                ratio *= factor;
            }
        }
        remove = min(1.0, 1.30 / max(1.e-14, max(local, ratio * (1.30 / 4.0))));
    }
    workgroupBarrier();
    if l.valid {
        samples[l.slot + permutation(l.k, n)] = a[at] * remove;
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
    let len = n / 2u;
    let l = lane_for(g, lane, len, n);
    if l.valid {
        var u = b[l.base + l.k * n + l.line];
        var v = conj(b[l.base + (len - l.k) * n + l.line]);
        // At k=0 the pair contains the self-conjugate DC and Nyquist bins.
        if l.k == 0u {
            u.y = 0.0;
            v.y = 0.0;
        }
        let pair = 0.5 * (u + v) + times_i(cmul(root(l.k, true), 0.5 * (u - v)));
        samples[l.slot + permutation(l.k, len)] = pair;
    }
    workgroupBarrier();
    let value = fft(l.slot, l.k, len, true, l.valid);
    if l.valid {
        let k = 2u * l.k;
        let weights = vec2f(window(vec2u(k, l.line)), window(vec2u(k + 1u, l.line)));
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
    var total = 0.0;
    for(var y = 0u; y < 4u; y++) {
        let offset = (last.x + parity(last.y - y)) & 1u;
        for(var x = 0u; x < 2u; x++) {
            let block = last - vec2u(2u * x + offset, y);
            let v = off - block * hop;
            let base = block_index(vec2u(block.x / 2u, block.y)) * stored_columns() * n;
            let pair = a[base + v.y * (n / 2u) + v.x / 2u];
            total += pair[v.x & 1u];
        }
    }
    // Squared sine tapers sum to two on the staggered lattice.
    deltas[k + p.shape.y * size.x * size.y] = -0.5 * total;
}

@compute @workgroup_size(64)
fn separate(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let k = index_1d(id, groups);
    let size = vec2u(p.output.zw);
    let count = size.x * size.y;
    if k >= count {
        return;
    }
    let pixel = p.output.xy + vec2i(point(k, size.x));
    let rgb = source[read_index(pixel)].rgb;
    let y = dot(Y, rgb);
    let light = linear_change(y, deltas[k]);
    var colour = vec3f(0.0);
    if p.shape.z == 3u {
        // Cache the joint endpoint. The final blend accounts for any
        // brightness grain retained by a lower luminance amount.
        let before = magnitude(y);
        let after = magnitude(y + light);
        let change = vec2f(deltas[k + count], deltas[k + count * 2u]);
        let rb = change * after + (rgb.rb - vec2f(y)) * ((after - before) / before);
        colour = constant_luminance(rb);
    }
    correction[k] = vec4f(colour, light);
}
