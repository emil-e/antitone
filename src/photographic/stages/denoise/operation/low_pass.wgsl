struct Parameters {
    bounds: vec4i,
    step: vec4i,
}

fn tap(p: vec2i, parameters: Parameters) -> vec3f {
    let q = clamp(p, parameters.bounds.xy, parameters.bounds.zw - vec2i(1));
    return input_0(q).rgb;
}

fn pixel(p: vec2i, position: vec2f, parameters: Parameters) -> vec4f {
    let step = parameters.step.xy;
    let center = input_0(p);
    // Center the weighted sum to keep uniform signed/HDR light unchanged.
    let near = (tap(p - step, parameters) - center.rgb) + (tap(p + step, parameters) - center.rgb);
    let far = (tap(p - 2 * step, parameters) - center.rgb)
        + (tap(p + 2 * step, parameters) - center.rgb);
    return vec4f(center.rgb + 0.25 * near + 0.0625 * far, center.w);
}
