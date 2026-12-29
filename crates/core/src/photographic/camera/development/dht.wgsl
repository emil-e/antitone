// SPDX-License-Identifier: LGPL-2.1-only
// Copyright 2013 Anton Petrusevich. Derived from LibRaw 0.22.3 DHT.
// Antitone modifications (2026-12-29): corrected ranges/borders and GPU immutable cleanup.
// Floating active-area reconstruction preserves the signed measurement and clipping evidence.
// See crates/raw/native/dht/README.md and crates/raw/native/dht/LICENSE.LGPL-2.1.

struct Parameters {
    size: vec2u,
    padded: vec2u,
    offset: vec2u,
    output_size: vec2u,
    origin: vec2u,
    red: vec2u,
}

@group(0) @binding(0)
var<uniform> args: Parameters;
@group(0) @binding(1)
var<storage, read> original: array<vec4f>;
@group(0) @binding(2)
var<storage, read> mosaic: array<f32>;
@group(0) @binding(3)
var<storage, read_write> cleaned: array<f32>;
@group(0) @binding(4)
var<storage, read_write> green: array<f32>;
@group(0) @binding(5)
var<storage, read_write> rb: array<vec2f>;
@group(0) @binding(6)
var<storage, read_write> directions: array<u32>;
@group(0) @binding(7)
var<storage, read_write> refined: array<u32>;
@group(0) @binding(8)
var<storage, read_write> result: array<vec4f>;

// DHT's half-code floor and dark defect threshold expressed in nominal whites.
const FLOOR: f32 = 0.5 / 65535.0;
const DARK: f32 = 1024.0 / 65535.0;
const GUARD = vec2u(4);

const HVSH = 1u;
const HOR = 2u;
const VER = 4u;
const DIASH = 8u;
const LURD = 16u;
const RULD = 32u;

// The even guard leaves both Bayer and checkerboard phases unchanged.
// A green site differs from red on one axis, blue on both.
fn colour(p: vec2i) -> u32 {
    let parity = ((vec2u(p) + args.origin) ^ args.red) & vec2u(1);
    return parity.x + parity.y;
}

fn index(p: vec2i) -> u32 {
    return u32(p.y) * args.padded.x + u32(p.x);
}

fn inside(p: vec2u) -> bool {
    return all(p >= GUARD) && all(p < args.size + GUARD);
}

fn measured(p: vec2u) -> vec2f {
    return original[p.y * args.size.x + p.x].xy;
}

fn distance(a: f32, b: f32) -> f32 {
    if a > b {
        return a / b;
    }
    return b / a;
}

fn bound(v: f32, a: f32, b: f32) -> f32 {
    var value = v;
    let low = min(a, b) / 1.2;
    let high = max(a, b) * 1.2;
    if value < low {
        let s = low * 0.6;
        let o = low - value;
        value = low - sqrt(s * (o + s)) + s;
    } else if value > high {
        let s = high * 0.4;
        let o = value - high;
        value = high + sqrt(s * (o + s)) - s;
    }
    return max(value, FLOOR);
}

fn m(p: vec2i) -> f32 {
    return mosaic[index(p)];
}

fn g(p: vec2i) -> f32 {
    return green[index(p)];
}

fn pair(p: vec2i) -> vec2f {
    return rb[u32(p.y) * (args.padded.x / 2u) + u32(p.x) / 2u];
}

@compute @workgroup_size(16, 16)
fn prepare(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.padded) {
        return;
    }
    var value = FLOOR;
    if inside(pos.xy) {
        value = max(measured(pos.xy - GUARD).x, FLOOR);
    }
    cleaned[index(vec2i(pos.xy))] = value;
}

fn hot_value(i: u32) -> f32 {
    let pitch = args.padded.x;
    let two = 2u * pitch;
    let c = mosaic[i];
    let right = mosaic[i + 2u];
    var extreme = false;
    if c > right {
        extreme =
            c > mosaic[i - 2u] && c > mosaic[i - two] && c > mosaic[i + two] && c > mosaic[i + 1u]
            && c > mosaic[i - 1u] && c > mosaic[i - pitch] && c > mosaic[i + pitch];
    } else if c < right && c < DARK {
        extreme =
            c < mosaic[i - 2u] && c < mosaic[i - two] && c < mosaic[i + two] && c < mosaic[i + 1u]
            && c < mosaic[i - 1u] && c < mosaic[i - pitch] && c < mosaic[i + pitch];
    }
    if !extreme {
        return c;
    }
    var avg = 0.0;
    avg += mosaic[i - two - 2u];
    avg += mosaic[i - two];
    avg += mosaic[i - two + 2u];
    avg += mosaic[i - 2u];
    avg += right;
    avg += mosaic[i + two - 2u];
    avg += mosaic[i + two];
    avg += mosaic[i + two + 2u];
    avg /= 8.0;
    if distance(c, avg) <= 64.0 {
        return c;
    }
    let dv = distance(mosaic[i - two] * mosaic[i - pitch], mosaic[i + two] * mosaic[i + pitch]);
    let dh = distance(mosaic[i - 2u] * mosaic[i - 1u], right * mosaic[i + 1u]);
    if dv > dh {
        return (right + mosaic[i - 2u]) / 2.0;
    }
    return (mosaic[i - two] + mosaic[i + two]) / 2.0;
}

@compute @workgroup_size(16, 16)
fn hot(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.padded) {
        return;
    }
    let i = index(vec2i(pos.xy));
    if inside(pos.xy) {
        cleaned[i] = hot_value(i);
    } else {
        cleaned[i] = FLOOR;
    }
}

fn hv_metric(p: vec2i, delta: vec2i) -> f32 {
    let centre = m(p);
    let before = m(p - 2 * delta);
    let after = m(p + 2 * delta);
    let h1 = 2.0 * m(p - delta) / (before + centre);
    let h2 = 2.0 * m(p + delta) / (after + centre);
    // Compare eighth roots: the DHT metric's eighth power can overflow
    // even for normalized mosaics containing a near-black sample.
    let k = distance(h1, h2) * distance(centre * centre, before * after);
    let far = distance(m(p - 3 * delta) * m(p + 3 * delta), m(p - delta) * m(p + delta));
    return k * sqrt(sqrt(sqrt(far)));
}

@compute @workgroup_size(16, 16)
fn hv_directions(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.padded) {
        return;
    }
    if !inside(pos.xy) {
        directions[index(vec2i(pos.xy))] = 0u;
        return;
    }
    let p = vec2i(pos.xy);
    let i = index(p);
    let dv = hv_metric(p, vec2i(0, 1));
    let dh = hv_metric(p, vec2i(1, 0));
    let strong = select(0u, HVSH, distance(dh, dv) > 2.0);
    directions[i] = select(VER, HOR, dh < dv) | strong;
}

// Each dispatch updates one parity and reads only the other parity's neighbours.
fn checker(p: vec2i) {
    let i = index(p);
    var d = directions[i];
    if (d & HVSH) != 0u {
        return;
    }
    let up = directions[index(p + vec2i(0, -1))];
    let down = directions[index(p + vec2i(0, 1))];
    let left = directions[index(p + vec2i(-1, 0))];
    let right = directions[index(p + vec2i(1, 0))];
    let nv = ((up & VER) + (down & VER) + (left & VER) + (right & VER)) / VER;
    let nh = ((up & HOR) + (down & HOR) + (left & HOR) + (right & HOR)) / HOR;
    var codir = (left & HOR) != 0u || (right & HOR) != 0u;
    if (d & VER) != 0u {
        codir = (up & VER) != 0u || (down & VER) != 0u;
    }
    if !codir {
        if (d & VER) != 0u && nh > 2u {
            d = (d & ~VER) | HOR;
        }
        if (d & HOR) != 0u && nv > 2u {
            d = (d & ~HOR) | VER;
        }
        directions[i] = d;
    }
}

@compute @workgroup_size(16, 16)
fn checker0(@builtin(global_invocation_id) pos: vec3u) {
    let site = pos.xy + args.origin;
    if inside(pos.xy) && (site.x & 1u) == (site.y & 1u) {
        checker(vec2i(pos.xy));
    }
}

@compute @workgroup_size(16, 16)
fn checker1(@builtin(global_invocation_id) pos: vec3u) {
    let site = pos.xy + args.origin;
    if inside(pos.xy) && (site.x & 1u) != (site.y & 1u) {
        checker(vec2i(pos.xy));
    }
}

@compute @workgroup_size(16, 16)
fn hv_refine(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.padded) {
        return;
    }
    let p = vec2i(pos.xy);
    let i = index(p);
    var d = directions[i];
    if inside(pos.xy) && (d & HVSH) == 0u {
        let vertical = directions[index(p + vec2i(0, -1))] & directions[index(p + vec2i(0, 1))];
        let horizontal = directions[index(p + vec2i(-1, 0))] & directions[index(p + vec2i(1, 0))];
        let all = vertical & horizontal;
        if (d & VER) != 0u && (all & HOR) != 0u {
            d = (d & ~VER) | HOR;
        }
        if (d & HOR) != 0u && (all & VER) != 0u {
            d = (d & ~HOR) | VER;
        }
    }
    refined[i] = d;
}

@compute @workgroup_size(16, 16)
fn make_green(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.padded) {
        return;
    }
    let p = vec2i(pos.xy);
    let i = index(p);
    if !inside(pos.xy) {
        green[i] = FLOOR;
        return;
    }
    if colour(p) == 1u {
        green[i] = m(p);
        return;
    }
    var delta = vec2i(1, 0);
    if (refined[i] & VER) != 0u {
        delta = vec2i(0, -1);
    }
    let centre = m(p);
    let a = m(p + delta);
    let b = m(p - delta);
    let h1 = 2.0 * a / (m(p + 2 * delta) + centre);
    let h2 = 2.0 * b / (m(p - 2 * delta) + centre);
    var b1 = 1.0 / distance(centre, m(p + 2 * delta));
    var b2 = 1.0 / distance(centre, m(p - 2 * delta));
    b1 *= b1;
    b2 *= b2;
    let value = centre * fma(b1, h1, b2 * h2) / (b1 + b2);
    green[i] = bound(value, a, b);
}

@compute @workgroup_size(16, 16)
fn diagonal_directions(@builtin(global_invocation_id) pos: vec3u) {
    if !inside(pos.xy) {
        return;
    }
    let p = vec2i(pos.xy);
    let centre = g(p);
    let dl = distance(g(p + vec2i(-1, -1)) * g(p + vec2i(1, 1)), centre * centre);
    let dr = distance(g(p + vec2i(-1, 1)) * g(p + vec2i(1, -1)), centre * centre);
    refined[index(p)] |= select(LURD, RULD, dr < dl) | select(0u, DIASH, distance(dl, dr) > 1.4);
}

@compute @workgroup_size(16, 16)
fn diagonal_refine(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.padded) {
        return;
    }
    let p = vec2i(pos.xy);
    let i = index(p);
    var d = refined[i];
    if inside(pos.xy) && (d & DIASH) == 0u {
        var all = 0xffffffffu;
        for(var dy = -1; dy <= 1; dy++) {
            for(var dx = -1; dx <= 1; dx++) {
                if dx != 0 || dy != 0 {
                    all &= refined[index(p + vec2i(dx, dy))];
                }
            }
        }
        if (d & LURD) != 0u && (all & RULD) != 0u {
            d = (d & ~LURD) | RULD;
        }
        if (d & RULD) != 0u && (all & LURD) != 0u {
            d = (d & ~RULD) | LURD;
        }
    }
    directions[i] = d;
}

@compute @workgroup_size(16, 16)
fn red_blue(@builtin(global_invocation_id) pos: vec3u) {
    if pos.x >= (args.padded.x / 2u) || pos.y >= args.padded.y {
        return;
    }
    let first = colour(vec2i(0, i32(pos.y)));
    let x = pos.x * 2u + select(0u, 1u, first == 1u);
    let p = vec2i(i32(x), i32(pos.y));
    let at = pos.y * (args.padded.x / 2u) + pos.x;
    if !inside(vec2u(p)) {
        rb[at] = vec2f(FLOOR);
        return;
    }
    let known = colour(p);
    let centre = g(p);
    let dy = select(1, -1, (directions[index(p)] & LURD) != 0u);
    let left = p + vec2i(-1, dy);
    let right = p + vec2i(1, -dy);
    let gl = g(left);
    let gr = g(right);
    let t1 = 1.0 / distance(centre, gl);
    let t2 = 1.0 / distance(centre, gr);
    let w1 = t1 * (t1 * t1);
    let w2 = t2 * (t2 * t2);
    let a = m(left);
    let b = m(right);
    let value = bound(centre * (w1 * a / gl + w2 * b / gr) / (w1 + w2), a, b);
    if known == 0u {
        rb[at] = vec2f(m(p), value);
    } else {
        rb[at] = vec2f(value, m(p));
    }
}

fn pixel(p: vec2i) -> vec3f {
    if colour(p) != 1u {
        let v = pair(p);
        return vec3f(v.x, g(p), v.y);
    }
    var delta = vec2i(1, 0);
    if (directions[index(p)] & VER) != 0u {
        delta = vec2i(0, -1);
    }
    let centre = g(p);
    let ga = g(p + delta);
    let gb = g(p - delta);
    var w1 = 1.0 / distance(centre, ga);
    var w2 = 1.0 / distance(centre, gb);
    w1 *= w1;
    w2 *= w2;
    let a = pair(p + delta);
    let b = pair(p - delta);
    var rgb = vec3f(0, centre, 0);
    rgb.x = bound(centre * (w1 * a.x / ga + w2 * b.x / gb) / (w1 + w2), a.x, b.x);
    rgb.z = bound(centre * (w1 * a.y / ga + w2 * b.y / gb) / (w1 + w2), a.y, b.y);
    return rgb;
}

// An output within four sites of the assembled boundary necessarily touches
// the true sensor border: internal tile edges have the full DHT support.
fn neighbour_mean(site: vec2u) -> vec3f {
    var sums = vec3f(0);
    var counts = vec3f(0);
    let lo = max(site, vec2u(1)) - 1u;
    let hi = min(site + 2u, args.size);
    for(var y = lo.y; y < hi.y; y++) {
        for(var x = lo.x; x < hi.x; x++) {
            let q = vec2u(x, y);
            let channel = colour(vec2i(q));
            sums[channel] += measured(q).x;
            counts[channel] += 1.0;
        }
    }
    return sums / max(counts, vec3f(1));
}

@compute @workgroup_size(16, 16)
fn finish(@builtin(global_invocation_id) pos: vec3u) {
    if any(pos.xy >= args.output_size) {
        return;
    }
    let site = pos.xy + args.offset;
    let p = vec2i(site + GUARD);
    var rgb: vec3f;
    if any(site < GUARD) || any(site + GUARD >= args.size) {
        rgb = neighbour_mean(site);
    } else {
        rgb = pixel(p);
        // DHT's ratios need strictly positive operands. Where an inferred
        // channel hits that numerical floor, interpolate signed measurements
        // instead: the guard is not evidence of light above sensor black.
        if any(rgb <= vec3f(FLOOR)) {
            rgb = select(rgb, neighbour_mean(site), rgb <= vec3f(FLOOR));
        }
    }
    let sample = measured(site);
    rgb[colour(p)] = sample.x;
    result[pos.y * args.output_size.x + pos.x] = vec4f(rgb, sample.y);
}
