// Base light, inverse linear response, then the preconditioned quadratic's
// doubled square coefficients (RR GG BB) and mixed terms (RG GB BR).
@group(0) @binding(1)
var<uniform> acquisition: array<vec4f, 10>;

fn colour_density(pixel: vec4f, position: vec2f) -> vec4f {
    let reference = acquisition[0];
    return vec4f(
            optical_density(pixel.r, reference.r),
            optical_density(pixel.g, reference.g),
            optical_density(pixel.b, reference.b),
            pixel.w,
        );
}

// Use the same multiply-add order whether the graph fuses the scanner with
// downstream work or stores a positive for healing. A different rounding in
// one Newton step can otherwise change pixels outside the repair mask.
fn weighted_sum(a: vec3f, b: vec3f, c: vec3f, weights: vec3f) -> vec3f {
    return fma(c, weights.zzz, fma(b, weights.yyy, a * weights.x));
}

fn inner(a: vec3f, b: vec3f) -> f32 {
    return fma(a.z, b.z, fma(a.y, b.y, a.x * b.x));
}

fn cofactor(a: vec3f, b: vec3f) -> vec3f {
    return fma(a.yzx, b.zxy, -a.zxy * b.yzx);
}

// Solve the tangent equation at a point where the forward map cannot fold.
// See Scanner::apply for the norm bound and quadratic intercept.
fn scanner_step(x: vec3f, y: vec3f) -> vec3f {
    let rg = acquisition[7].xyz;
    let gb = acquisition[8].xyz;
    let br = acquisition[9].xyz;
    let dr = weighted_sum(acquisition[4].xyz, rg, br, x);
    let dg = weighted_sum(acquisition[5].xyz, gb, rg, x.yzx);
    let db = weighted_sum(acquisition[6].xyz, br, gb, x.zxy);

    let norm = sqrt(inner(dr, dr) + inner(dg, dg) + inner(db, db));
    let excess = max(norm - 0.7, 0.0);
    let scale = inverseSqrt(fma(5.0 * excess, excess, 1.0));
    let half_t = x * (0.5 * scale);
    let correction = weighted_sum(dr, dg, db, half_t);
    let rhs = fma(correction, vec3f(scale), y);

    let a = fma(dr, vec3f(scale), vec3f(1.0, 0.0, 0.0));
    let b = fma(dg, vec3f(scale), vec3f(0.0, 1.0, 0.0));
    let c = fma(db, vec3f(scale), vec3f(0.0, 0.0, 1.0));
    let bc = cofactor(b, c);
    let ca = cofactor(c, a);
    let ab = cofactor(a, b);
    return vec3f(inner(rhs, bc), inner(rhs, ca), inner(rhs, ab)) / inner(a, bc);
}

fn characterize(pixel: vec4f, position: vec2f) -> vec4f {
    let y = weighted_sum(acquisition[1].xyz, acquisition[2].xyz, acquisition[3].xyz, pixel.xyz);
    var x = y;
    for(var i = 0; i < 4; i++) {
        x = scanner_step(x, y);
    }
    return vec4f(x, pixel.w);
}
