struct Parameters {
    bounds: vec4i,
    smooth_step: vec4i,
    strength: vec4f,
}

const LUMA = vec3f(0.27222872, 0.67408177, 0.05368951);

fn mask(p: vec2i, bounds: vec4i) -> f32 {
    return input_2(clamp(p, bounds.xy, bounds.zw - vec2i(1))).x;
}

fn pixel(
    p: vec2i,
    position: vec2f,
    high: vec4f,
    low: vec4f,
    base: vec4f,
    parameters: Parameters,
) -> vec4f {
    let x = vec2i(parameters.smooth_step.x, 0);
    let y = vec2i(0, parameters.smooth_step.y);
    let b = parameters.bounds;
    // Smooth the decision, not the colour residual. Only subtract from the
    // AP1 chroma plane so this pass does not remove luminance grain.
    let amount = 0.25 * mask(p, b)
        + 0.1875 * (mask(p - x, b) + mask(p + x, b) + mask(p - y, b) + mask(p + y, b));
    let band = high.rgb - low.rgb;
    let chroma = band - vec3f(dot(LUMA, band));
    return vec4f(base.rgb - parameters.strength.x * amount * chroma, base.w);
}
