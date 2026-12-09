alias Prepared = f32;
const PAIRED = false;
const STATE_ROWS = 1u;
const CONDITIONING_SCALE = 0.015;

fn noise_prior(frequency: f32) -> vec2f {
    // Direction evidence relieves the movable broad lobe, not the fine baseline.
    let fine = 0.85 * smoothstep(0.0, 1.0, log2(frequency / 0.085));
    let broad = p.prior.z * bell(log2(frequency / p.prior.y) / 1.05);
    return p.prior.x * vec2f(fine, broad);
}

fn observed_power(base: u32, xy: vec2u, z: vec2f) -> f32 {
    return dot(z, z);
}

fn condition(y: f32) -> f32 {
    let scale = CONDITIONING_SCALE;
    let magnitude = abs(y);
    if magnitude > 1e8 * scale {
        return sign(y) * (log(magnitude) - log(scale * 0.5));
    }
    return sign(y) * asinh(magnitude / scale);
}

fn prepare_sample(rgb: vec3f) -> Prepared {
    return condition(dot(Y, rgb));
}

fn components(sample: Prepared) -> vec2f {
    return vec2f(sample, 0.0);
}

fn uncondition(index: u32, delta: vec2f) -> vec4f {
    let y = dot(Y, source[index].rgb);
    return vec4f(linear_change(y, delta.x), 0.0, 0.0, 0.0);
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
