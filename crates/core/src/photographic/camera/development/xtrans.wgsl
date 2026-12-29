// SPDX-License-Identifier: LGPL-2.1-only
// Derived from Frank Markesteijn's X-Trans algorithm in LibRaw 0.22.3:
// src/demosaic/{xtrans,ahd}_demosaic.cpp, Copyright 2019-2025 LibRaw LLC,
// incorporating dcraw.c, Copyright 1997-2018 Dave Coffin.
// Antitone changes (2026-12-29): floating directional planes, signed sensor
// support, unclipped selection and reconstruction, and local edge estimates.
// See crates/raw/native/dht/LICENSE.LGPL-2.1.

struct Parameters {
    size: vec2u,
    offset: vec2u,
    output_size: vec2u,
    phase: vec2u,
    balance: vec4f,
    xyz: array<vec4f, 3>,
    rows: array<vec4u, 2>,
}

// Lanes: horizontal, vertical, descending diagonal, ascending diagonal.
struct Planes {
    r: vec4f,
    g: vec4f,
    b: vec4f,
}

@group(0) @binding(0)
var<uniform> args: Parameters;
@group(0) @binding(1)
var<storage, read> original: array<vec4f>;
@group(0) @binding(2)
var<storage, read_write> rgb: array<Planes>;
@group(0) @binding(3)
var<storage, read_write> first: array<Planes>;
@group(0) @binding(4)
var<storage, read_write> lab: array<Planes>;
@group(0) @binding(5)
var<storage, read_write> metric: array<vec4f>;
@group(0) @binding(6)
var<storage, read> other_metric: array<vec4f>;
@group(0) @binding(7)
var<storage, read_write> votes: array<vec2u>;
@group(0) @binding(8)
var<storage, read_write> result: array<vec4f>;

fn index(p: vec2i) -> u32 {
    return u32(p.y) * args.size.x + u32(p.x);
}

fn channel(p: vec2i) -> u32 {
    let q = (vec2u(p) + args.phase) % vec2u(6);
    let row = args.rows[q.y / 4u][q.y % 4u];
    return (row >> (2u * q.x)) & 3u;
}

// Offset from the nearest solitary green. One nonzero component marks
// an R/B pair, two mark a 2x2 green block.
fn arm(p: vec2i) -> vec2i {
    return vec2i((vec2u(p) + args.phase + 1u) % vec2u(3)) - 1;
}

fn interior(p: vec2u) -> bool {
    return all(p >= vec2u(3)) && all(p + 3u < args.size);
}

fn measured(p: vec2i) -> f32 {
    return original[index(p)].x * args.balance[channel(p)];
}

// Provide complete seed colours where directional stencils leave the sensor.
// A 3x3 neighbourhood alone can miss a colour at an X-Trans corner.
fn edge(p: vec2i) -> vec3f {
    var sum = vec3f(0);
    var count = vec3f(0);
    let lo = max(p - 2, vec2i(0));
    let hi = min(p + 3, vec2i(args.size));
    for(var y = lo.y; y < hi.y; y++) {
        for(var x = lo.x; x < hi.x; x++) {
            let q = vec2i(x, y);
            let f = channel(q);
            let v = vec2f(q - p);
            let weight = 1.0 / (1.0 + dot(v, v));
            sum[f] += measured(q) * weight;
            count[f] += weight;
        }
    }
    var value = sum / select(vec3f(1), count, count > vec3f(0));
    value[channel(p)] = measured(p);
    return value;
}

fn diagonal(a: vec2i, descending: bool) -> vec2i {
    if descending {
        return vec2i(a.x + a.y);
    }
    return vec2i(1, -1) * (a.x - a.y);
}

fn diagonal_green(p: vec2i, h: vec2i, centre: f32) -> f32 {
    let detail = 2.0 * centre - measured(p + 3 * h) - measured(p - 3 * h);
    return (164.0 * measured(p + h) + 92.0 * measured(p - 2 * h) + 33.0 * detail) / 256.0;
}

// Local green extrema bound the directional estimates, not the sensor white.
fn bounds(p: vec2i, a: vec2i) -> vec2f {
    let v = a.yx;
    let g0 = measured(p + v);
    let g1 = measured(p - v);
    let g2 = measured(p - a);
    let g3 = measured(p + 2 * a);
    let g4 = measured(p + a + v);
    let g5 = measured(p + a - v);
    let lo = min(min(g0, g1), min(g2, g3));
    let hi = max(max(g0, g1), max(g2, g3));
    return vec2f(min(lo, min(g4, g5)), max(hi, max(g4, g5)));
}

@compute @workgroup_size(16, 16)
fn seed(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.size) {
        return;
    }
    let p = vec2i(pos.xy);
    let i = index(p);
    if !interior(pos.xy) {
        let c = edge(p);
        rgb[i] = Planes(vec4f(c.r), vec4f(c.g), vec4f(c.b));
        return;
    }
    let centre = measured(p);
    if channel(p) == 1u {
        rgb[i] = Planes(vec4f(0), vec4f(centre), vec4f(0));
        return;
    }

    let a = arm(p);
    let v = a.yx;
    let near = measured(p + v) + measured(p - v);
    let far = measured(p + 2 * v) + measured(p - 2 * v);
    let across = (174.0 * near - 46.0 * far) / 256.0;
    let detail = centre - measured(p - 2 * a);
    let along = (223.0 * measured(p - a) + 33.0 * measured(p + 2 * a) + 92.0 * detail) / 256.0;
    let axes = select(vec2f(across, along), vec2f(along, across), a.x != 0);
    let down = diagonal_green(p, diagonal(a, true), centre);
    let up = diagonal_green(p, diagonal(a, false), centre);
    let range = bounds(p, a);
    let green = clamp(vec4f(axes, down, up), vec4f(range.x), vec4f(range.y));
    rgb[i] = Planes(vec4f(centre), green, vec4f(centre));
}

fn rb(c: Planes, red: bool) -> vec4f {
    return select(c.b, c.r, red);
}

fn revised(p: vec2i, offset: vec2i, lane: u32, red: bool) -> f32 {
    let a = rgb[index(p + offset)];
    let b = rgb[index(p - 2 * offset)];
    let d1 = a.g[lane] - rb(a, red)[lane];
    let d2 = b.g[lane] - rb(b, red)[lane];
    return measured(p) + (2.0 * d1 + d2) / 3.0;
}

// Only R/B sites change; both sampled neighbours are measured-green sites.
@compute @workgroup_size(16, 16)
fn refine_green(@builtin(global_invocation_id) pos: vec3u) {
    if !interior(pos.xy) {
        return;
    }
    let p = vec2i(pos.xy);
    let f = channel(p);
    if f == 1u {
        return;
    }
    let a = arm(p);
    let axis = select(1u, 0u, a.x != 0);
    var green = rgb[index(p)].g;
    green[axis] = revised(p, -a, axis, f == 0u);
    green.z = revised(p, diagonal(a, true), 2u, f == 0u);
    green.w = revised(p, diagonal(a, false), 3u, f == 0u);
    let range = bounds(p, a);
    rgb[index(p)].g = clamp(green, vec4f(range.x), vec4f(range.y));
}

struct Estimate {
    colour: vec4f,
    cost: vec4f,
}

fn estimate(p: vec2i, v: vec2i) -> Estimate {
    let lo = rgb[index(p - v)];
    let hi = rgb[index(p + v)];
    let red = channel(p + v) == 0u;
    let left = rb(lo, red);
    let right = rb(hi, red);
    let curvature = 2.0 * rgb[index(p)].g - lo.g - hi.g;
    let difference = (lo.g - left) - (hi.g - right);
    return Estimate(
            0.5 * (left + right + curvature),
            curvature * curvature + difference * difference,
        );
}

// Both colours have symmetric measured pairs on each axis. Diagonal
// candidates use the lower joint residual of the two axes.
@compute @workgroup_size(16, 16)
fn solitary(@builtin(global_invocation_id) pos: vec3u) {
    if !interior(pos.xy) {
        return;
    }
    let p = vec2i(pos.xy);
    if any(arm(p) != vec2i(0)) {
        return;
    }
    let h1 = estimate(p, vec2i(1, 0));
    let h2 = estimate(p, vec2i(2, 0));
    let v1 = estimate(p, vec2i(0, 1));
    let v2 = estimate(p, vec2i(0, 2));
    var horizontal = h1.cost + h2.cost < v1.cost + v2.cost;
    horizontal.x = true;
    horizontal.y = false;
    let near_h = select(v2.colour, h1.colour, horizontal);
    let near_v = select(v1.colour, h2.colour, horizontal);
    let right_red = channel(p + vec2i(1, 0)) == 0u;
    rgb[index(p)].r = select(near_v, near_h, right_red);
    rgb[index(p)].b = select(near_h, near_v, right_red);
}

// Read only green from other R/B sites during this dispatch. The measured
// colour comes directly from the input; the missing colour is written once.
@compute @workgroup_size(16, 16)
fn opposite(@builtin(global_invocation_id) pos: vec3u) {
    if !interior(pos.xy) {
        return;
    }
    let p = vec2i(pos.xy);
    let f = channel(p);
    if f == 1u {
        return;
    }
    let i = index(p);
    let a = arm(p);
    let v = 3 * a.yx;
    let g = rgb[i].g;
    let s = rgb[index(p - a)];
    let da = g - s.g;
    let db = g - rgb[index(p + a)].g;
    let dc = g - rgb[index(p - v)].g;
    let dd = g - rgb[index(p + v)].g;
    var value = 0.5 * (rb(s, f == 2u) + measured(p + a) + da + db);
    let far = 0.5 * (measured(p - v) + measured(p + v) + dc + dd);
    let lane = select(0u, 1u, a.x != 0);
    if (abs(da[lane]) + abs(db[lane])) >= 2.0 * (abs(dc[lane]) + abs(dd[lane])) {
        value[lane] = far[lane];
    }
    if f == 0u {
        rgb[i].b = value;
    } else {
        rgb[i].r = value;
    }
}

fn chroma(p: vec2i, lane: u32) -> vec2f {
    let c = rgb[index(p)];
    return vec2f(c.r[lane], c.b[lane]) - c.g[lane];
}

fn asymmetric(p: vec2i, v: vec2i, lane: u32) -> vec2f {
    return (2.0 * chroma(p - v, lane) + chroma(p + 2 * v, lane)) / 3.0;
}

// Green blocks interpolate chroma solely from solitary greens or R/B sites.
@compute @workgroup_size(16, 16)
fn block(@builtin(global_invocation_id) pos: vec3u) {
    if !interior(pos.xy) {
        return;
    }
    let p = vec2i(pos.xy);
    let a = arm(p);
    if any(a == vec2i(0)) {
        return;
    }
    let h = asymmetric(p, vec2i(a.x, 0), 0u);
    let v = asymmetric(p, vec2i(0, a.y), 1u);
    let d = select(3u, 2u, a.x == a.y);
    let along = asymmetric(p, a, d);
    let across = vec2i(a.x, -a.y);
    let other = 0.5 * (chroma(p + across, 5u - d) + chroma(p - across, 5u - d));
    let down = select(other, along, d == 2u);
    let up = select(along, other, d == 2u);
    let i = index(p);
    let green = rgb[i].g;
    rgb[i].r = green + vec4f(h.x, v.x, down.x, up.x);
    rgb[i].b = green + vec4f(h.y, v.y, down.y, up.y);
}

@compute @workgroup_size(16, 16)
fn preserve(@builtin(global_invocation_id) pos: vec3u) {
    if all(pos.xy < args.size) {
        let i = index(vec2i(pos.xy));
        first[i] = rgb[i];
    }
}

fn lab_curve(row: vec3f, c: Planes) -> vec4f {
    let v = row.r * c.r + row.g * c.g + row.b * c.b;
    let root = pow(max(v, vec4f(0)), vec4f(1.0 / 3.0));
    return select(7.787 * v + 16.0 / 116.0, root, v > vec4f(0.008856));
}

@compute @workgroup_size(16, 16)
fn to_lab(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.size) {
        return;
    }
    let i = index(vec2i(pos.xy));
    let c = rgb[i];
    let x = lab_curve(args.xyz[0].xyz, c);
    let y = lab_curve(args.xyz[1].xyz, c);
    let z = lab_curve(args.xyz[2].xyz, c);
    // Fold the cross terms of the directional metric into the coordinates
    // before taking second differences. Constant Lab offsets cancel.
    lab[i] = Planes(116.0 * y, 500.0 * (x - 0.5 * y), 100.0 * y - 200.0 * z);
}

fn score(p: vec2i, v: vec2i, lane: u32) -> f32 {
    let a = lab[index(p - v)];
    let b = lab[index(p)];
    let c = lab[index(p + v)];
    let dl = 2.0 * b.r[lane] - a.r[lane] - c.r[lane];
    let da = 2.0 * b.g[lane] - a.g[lane] - c.g[lane];
    let db = 2.0 * b.b[lane] - a.b[lane] - c.b[lane];
    return dl * dl + da * da + db * db;
}

fn margin(p: vec2u, distance: u32) -> bool {
    return any(p < vec2u(distance)) || any(p + distance >= args.size);
}

@compute @workgroup_size(16, 16)
fn derivatives(@builtin(global_invocation_id) pos: vec3u) {
    if margin(pos.xy, 1u) {
        return;
    }
    let p = vec2i(pos.xy);
    metric[index(p)] = vec4f(
            score(p, vec2i(1, 0), 0u),
            score(p, vec2i(0, 1), 1u),
            score(p, vec2i(1, 1), 2u),
            score(p, vec2i(1, -1), 3u),
        );
}

fn pack_counts(v: vec4u) -> u32 {
    return v.x | (v.y << 8u) | (v.z << 16u) | (v.w << 24u);
}

fn counts(n: u32) -> vec4u {
    return (vec4u(n) >> vec4u(0, 8, 16, 24)) & vec4u(255);
}

@compute @workgroup_size(16, 16)
fn homogeneity(@builtin(global_invocation_id) pos: vec3u) {
    if margin(pos.xy, 2u) {
        return;
    }
    let p = vec2i(pos.xy);
    let i = index(p);
    let m = min(metric[i], other_metric[i]);
    let limit = vec4f(8.0 * min(min(m.x, m.y), min(m.z, m.w)));
    var a = vec4u(0);
    var b = vec4u(0);
    for(var y = -1; y <= 1; y++) {
        for(var x = -1; x <= 1; x++) {
            let j = index(p + vec2i(x, y));
            a += vec4u(metric[j] <= limit);
            b += vec4u(other_metric[j] <= limit);
        }
    }
    votes[i] = vec2u(pack_counts(a), pack_counts(b));
}

fn weighted(c: Planes, w: vec4f) -> vec3f {
    return vec3f(dot(c.r, w), dot(c.g, w), dot(c.b, w));
}

fn select_rgb(p: vec2i) -> vec3f {
    let i = index(p);
    let initial = first[i];
    if margin(vec2u(p), 4u) {
        return weighted(initial, vec4f(0.25));
    }
    // Each byte sums at most 25 x 9 votes, so lanes never carry.
    var total = vec2u(0);
    for(var y = -2; y <= 2; y++) {
        for(var x = -2; x <= 2; x++) {
            total += votes[index(p + vec2i(x, y))];
        }
    }
    let a = counts(total.x);
    let b = counts(total.y);
    let best = max(a, b);
    let high = max(max(best.x, best.y), max(best.z, best.w));
    let threshold = max(best, vec4u(high - high / 8u));
    let wa = vec4f(a >= threshold);
    let wb = vec4f(b >= threshold);
    return (weighted(initial, wa) + weighted(rgb[i], wb)) / dot(wa + wb, vec4f(1));
}

@compute @workgroup_size(16, 16)
fn finish(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.output_size) {
        return;
    }
    let p = vec2i(pos.xy + args.offset);
    let site = original[index(p)];
    var value = select_rgb(p) / args.balance.xyz;
    value[channel(p)] = site.x;
    result[pos.y * args.output_size.x + pos.x] = vec4f(value, site.y);
}
