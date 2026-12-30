struct Params {
    src: vec4i,
    dst: vec4i,
    axis: u32,
    radius: i32,
    mask: u32,
    sigma: f32,
}
@group(0) @binding(0)
var<uniform> p: Params;
@group(0) @binding(1)
var<storage, read> input_pixels: array<vec4f>;
@group(0) @binding(2)
var<storage, read_write> output_pixels: array<vec4f>;
@group(0) @binding(3)
var<storage, read> table: array<vec4f>;

fn at(q: vec2i) -> vec4f {
    let c = clamp(q, vec2i(0), p.src.zw - vec2i(1));
    let value = input_pixels[c.y * p.src.z + c.x];
    return vec4f(max(value.rg, vec2f(0.)), 0., value.w);
}

fn covered(v: vec4f) -> bool {
    return p.mask == 0u || (u32(v.w) & p.mask) != 0u;
}

// Each sample contributes to four neighbouring outputs. Zero lanes outside
// each centre's own support keep the result independent of dispatch alignment.
@compute @workgroup_size(64)
fn weights(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let k = i32(id.x + id.y * n.x * 64u);
    if k >= 2 * p.radius + 4 {
        return;
    }
    let offset = vec4i(k - p.radius) - vec4i(0, 1, 2, 3);
    let z = vec4f(offset) / max(p.sigma, 1e-6);
    // Bound the unnormalized sum even for very bright light. The common
    // factor cancels when dividing by the covered mass.
    let w = exp(-0.5 * z * z) * (0.25 / f32(p.radius));
    output_pixels[k] = select(vec4f(0.), w, abs(offset) <= vec4i(p.radius));
}

@compute @workgroup_size(64)
fn blur(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let i = i32(id.x + id.y * n.x * 64u);
    let horiz = p.axis == 0u;
    let width = select(p.dst.z, (p.dst.z + 3) / 4, horiz);
    let step = select(vec2i(0, 1), vec2i(1, 0), horiz);
    let d = vec2i(i % width, i / width) * (vec2i(1) + 3 * step);
    if any(d >= p.dst.zw) {
        return;
    }
    let base = p.dst.xy - p.src.xy + d;
    let a = at(base);
    let b = at(base + step);
    let c = at(base + 2 * step);
    let e = at(base + 3 * step);
    // Subtract a covered centre to keep constants exact, even on an HDR plate.
    let valid = vec4<bool>(covered(a), covered(b), covered(c), covered(e));
    let red = select(vec4f(0.), vec4f(a.r, b.r, c.r, e.r), valid);
    let green = select(vec4f(0.), vec4f(a.g, b.g, c.g, e.g), valid);
    var r = vec4f(0.);
    var g = vec4f(0.);
    var mass = vec4f(0.);
    for(var k = 0; k < 2 * p.radius + 4; k++) {
        let v = at(base + (k - p.radius) * step);
        if covered(v) {
            let w = table[k];
            r += w * (vec4f(v.r) - red);
            g += w * (vec4f(v.g) - green);
            mass += w;
        }
    }
    let present = mass > vec4f(0.);
    let divisor = select(vec4f(1.), mass, present);
    let rr = select(vec4f(a.r, b.r, c.r, e.r), red + r / divisor, present);
    let gg = select(vec4f(a.g, b.g, c.g, e.g), green + g / divisor, present);
    let coverage = vec4f(a.w, b.w, c.w, e.w);
    for(var j = 0; j < 4; j++) {
        let pos = d + j * step;
        if all(pos < p.dst.zw) {
            output_pixels[pos.y * p.dst.z + pos.x] = vec4f(rr[j], gg[j], 0., coverage[j]);
        }
    }
}

struct Mix {
    src: vec4i,
    dst: vec4i,
    fractions: vec2f,
    tail: f32,
}
@group(0) @binding(4)
var<storage, read> narrow: array<vec4f>;
@group(0) @binding(5)
var<storage, read> broad: array<vec4f>;
@group(0) @binding(6)
var<uniform> blend: Mix;

@compute @workgroup_size(64)
fn redistribute(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let i = i32(id.x + id.y * n.x * 64u);
    if i >= blend.dst.z * blend.dst.w {
        return;
    }
    let q = blend.dst.xy - blend.src.xy + vec2i(i % blend.dst.z, i / blend.dst.z);
    let source = input_pixels[q.y * blend.src.z + q.x];
    let core = narrow[i].rg;
    let halo = core + blend.tail * (broad[i].rg - core);
    let delta = halo - max(source.rg, vec2f(0.));
    output_pixels[i] = vec4f(source.rg + blend.fractions * delta, source.zw);
}
