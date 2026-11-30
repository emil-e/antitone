struct Parameters {
    bounds: vec4i,
    sample_step: vec4i,
    thresholds: vec4f,
}

const LUMA = vec3f(0.27222872, 0.67408177, 0.05368951);

fn magnitude(p: vec2i, bounds: vec4i) -> vec2f {
    let q = clamp(p, bounds.xy, bounds.zw - vec2i(1));
    let low = input_1(q).rgb;
    let band = input_0(q).rgb - low;
    let light = dot(LUMA, band);
    let reference = max(abs(dot(LUMA, low)), 0.015);
    let chroma = length(clamp((band - vec3f(light)) / reference, vec3f(-1.0), vec3f(1.0)));
    return vec2f(abs(light) / reference, chroma);
}

fn middle(a: vec2f, b: vec2f, c: vec2f) -> vec2f {
    return max(min(a, b), min(max(a, b), c));
}

fn sorted(a: vec2f, b: vec2f, c: vec2f) -> array<vec2f, 3> {
    return array(min(min(a, b), c), middle(a, b, c), max(max(a, b), c));
}

fn pixel(p: vec2i, position: vec2f, parameters: Parameters) -> vec4f {
    let b = parameters.bounds;
    let center = magnitude(p, b);
    let reference = parameters.thresholds.xy;
    let factor = vec2f(1.8, 1.0);
    let lower = 0.7 * reference;
    let upper = 1.12 * reference;
    if all(center <= lower * factor) {
        return vec4f(1.0, 0.0, 0.0, 0.0);
    }
    if any(center >= 3.0 * upper * factor) {
        return vec4f(0.0);
    }

    let x = vec2i(parameters.sample_step.x, 0);
    let y = vec2i(0, parameters.sample_step.y);
    let top = sorted(magnitude(p - y - x, b), magnitude(p - y, b), magnitude(p - y + x, b));
    let mid = sorted(magnitude(p - x, b), center, magnitude(p + x, b));
    let bot = sorted(magnitude(p + y - x, b), magnitude(p + y, b), magnitude(p + y + x, b));
    // The median of nine is the median of the largest row minimum,
    // the median of the row medians, and the smallest row maximum.
    let typical = middle(
            max(max(top[0], mid[0]), bot[0]),
            middle(top[1], mid[1], bot[1]),
            min(min(top[2], mid[2]), bot[2]),
        );
    // The coefficient median is a noise proxy, not a texture classifier.
    // Clamp its influence so structure cannot become its own noise floor.
    let threshold = factor * clamp(typical * vec2f(2.1, 1.7), lower, upper);
    let noise = vec2f(1.0) - smoothstep(threshold, 3.0 * threshold, center);
    return vec4f(noise.x * noise.y, 0.0, 0.0, 0.0);
}
