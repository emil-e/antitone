struct Lens {
    input: vec4u,
    output: vec4u,
    support: vec4u,
    center: vec2f,
    radius: f32,
    scales: u32,
    attenuation: u32,
}

@group(0) @binding(0)
var<uniform> lens: Lens;
@group(0) @binding(1)
var<storage, read> profile: array<vec4f>;
@group(0) @binding(2)
var<storage, read> source: array<vec4f>;
@group(0) @binding(3)
var<storage, read_write> destination: array<vec4f>;

fn knots(count: u32, radius: f32) -> vec4f {
    let last = count - 1u;
    let x = clamp(radius * f32(last) - 0.5, 0., f32(last));
    let i = u32(x);
    return mix(profile[i], profile[min(i + 1u, last)], fract(x));
}

// Source attenuation belongs to the original samples, not their warped positions.
@compute @workgroup_size(64)
fn shade(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let i = id.x + id.y * n.x * 64u;
    if i >= lens.input.z * lens.input.w {
        return;
    }
    let p = lens.input.xy + vec2u(i % lens.input.z, i / lens.input.z);
    let r = length(vec2f(p) - lens.center) / lens.radius;
    destination[i] = vec4f(source[i].rgb / knots(lens.attenuation, r).w, 0.);
}

// Keep the displacement separate from the integer base so small chromatic
// shifts survive even far from the origin of a large sensor.
fn displacement(d: vec2f, c: u32) -> vec2f {
    let uv = d / lens.radius;
    let r2 = min(dot(uv, uv), 1.);
    if lens.scales != 0u {
        return d * knots(lens.scales, sqrt(r2))[c];
    }
    let a = profile[c];
    let t = profile[c + 3u].xy;
    let radial = a.x + r2 * (a.y + r2 * (a.z + r2 * a.w));
    let tangential = (vec2f(r2) + 2. * uv * uv) * t.yx + 2. * uv.x * uv.y * t;
    return d * radial + lens.radius * tangential;
}

// Catmull-Rom in differences: constants and integral samples remain exact.
fn cubic(v: vec4f, t: f32) -> f32 {
    let slope = v.z - v.y;
    let left = 0.5 * (v.z - v.x);
    let right = 0.5 * (v.w - v.y);
    return v.y
        + t * (left + t * (3. * slope - 2. * left - right + t * (left + right - 2. * slope)));
}

fn sample_channel(base: vec2i, delta: vec2f, c: u32) -> f32 {
    let lo = vec2i(lens.support.xy);
    let hi = vec2i(lens.support.xy + lens.support.zw) - 1;
    let shift = floor(delta);
    let at = base + vec2i(clamp(shift, vec2f(lo - base - 2), vec2f(hi - base + 1)));
    let t = delta - shift;
    var rows: vec4f;
    for(var y = 0; y < 4; y++) {
        var row: vec4f;
        for(var x = 0; x < 4; x++) {
            let p = clamp(at + vec2i(x - 1, y - 1), lo, hi);
            let local = vec2u(p) - lens.input.xy;
            row[x] = source[local.y * lens.input.z + local.x][c];
        }
        rows[y] = cubic(row, t.x);
    }
    return cubic(rows, t.y);
}

@compute @workgroup_size(64)
fn warp(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let i = id.x + id.y * n.x * 64u;
    if i >= lens.output.z * lens.output.w {
        return;
    }
    let p = lens.output.xy + vec2u(i % lens.output.z, i / lens.output.z);
    let d = vec2f(p) - lens.center;
    var rgb: vec3f;
    for(var c = 0u; c < 3u; c++) {
        rgb[c] = sample_channel(vec2i(p), displacement(d, c), c);
    }
    destination[i] = vec4f(rgb, 0.);
}
