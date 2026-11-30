struct Parameters {
    weights: vec4f,
    broad_weights_amount: vec4f,
}

const LUMA = vec3f(0.27222872, 0.67408177, 0.05368951);

fn suppression(magnitude: f32, threshold: f32) -> f32 {
    // Retain strong structure; fully suppress residuals below the lower threshold.
    return 1.0 - smoothstep(threshold, 3.0 * threshold, magnitude);
}

fn removed(high: vec3f, low: vec3f, weight: f32, amount: f32) -> f32 {
    // A band's reference must not depend on whether coarser bands are active.
    let reference = max(abs(dot(LUMA, low)), 0.015);
    let band = high - low;
    let light = dot(LUMA, band);
    let relative_light = abs(light) / reference;
    let luma_noise = suppression(relative_light, 0.025);
    return weight * (amount * luma_noise * light);
}

fn pixel(
    cell: vec2i,
    position: vec2f,
    source: vec4f,
    fine: vec4f,
    medium: vec4f,
    octave3: vec4f,
    octave4: vec4f,
    octave5: vec4f,
    octave6: vec4f,
    parameters: Parameters,
) -> vec4f {
    let amount = parameters.broad_weights_amount.z;
    let weights = parameters.weights;
    let noise =
        removed(source.rgb, fine.rgb, weights.x, amount)
        + removed(fine.rgb, medium.rgb, weights.y, amount)
        + removed(medium.rgb, octave3.rgb, weights.z, amount)
        + removed(octave3.rgb, octave4.rgb, weights.w, amount)
        + removed(octave4.rgb, octave5.rgb, parameters.broad_weights_amount.x, amount)
        + removed(octave5.rgb, octave6.rgb, parameters.broad_weights_amount.y, amount);
    return vec4f(source.rgb - vec3f(noise), source.w);
}
