struct Parameters {
    bounds: vec4i,
    step: vec4i,
    strength: vec4f,
}

const LUMA = vec3f(0.27222872, 0.67408177, 0.05368951);

fn chroma(rgb: vec3f) -> vec3f {
    return rgb - vec3f(dot(LUMA, rgb));
}

fn pixel(p: vec2i, position: vec2f, high: vec4f, base: vec4f, parameters: Parameters) -> vec4f {
    let low = input_1(p).rgb;
    let reference = max(abs(dot(LUMA, low)), 0.015);
    var contrast = 0.0;
    for(var y = -1; y <= 1; y += 1) {
        for(var x = -1; x <= 1; x += 1) {
            if x == 0 && y == 0 {
                continue;
            }
            let q = clamp(
                    p + vec2i(x, y) * parameters.step.xy,
                    parameters.bounds.xy,
                    parameters.bounds.zw - vec2i(1),
                );
            let difference = chroma(input_1(q).rgb - low) / reference;
            let limited = clamp(difference, vec3f(-1.0), vec3f(1.0));
            contrast = max(contrast, dot(limited, limited));
        }
    }
    // The fine bands share one attenuation in flat regions. Protect strong
    // colour structure using the smoother level, not the noisy residual.
    let protect = smoothstep(0.12, 0.36, sqrt(contrast));
    let removed = parameters.strength.x * (1.0 - 0.95 * protect) * chroma(high.rgb - low);
    return vec4f(base.rgb - removed, base.w);
}
