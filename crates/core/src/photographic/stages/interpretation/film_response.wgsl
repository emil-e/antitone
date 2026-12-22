struct Characteristic {
    gamma: f32,
    toe: f32,
    shoulder: f32,
    log_divisor: f32,
    join: f32,
    value: f32,
    slope: f32,
}

@group(0) @binding(0)
var<uniform> silver: Characteristic;

fn exposure(density: f32, curve: Characteristic) -> f32 {
    let ln10 = 2.302585092994046;
    if density >= curve.join {
        return curve.value + curve.slope * (1.0 - exp((curve.join - density) * ln10));
    }
    if density == 0.0 {
        return 0.0;
    }
    let q = curve.toe * ln10 * density / (curve.gamma - curve.shoulder * density);
    // Avoid cancellation near film base: exp(q) may round to one.
    var numerator = exp(q) - 1.0;
    if q < 0.01 {
        numerator = q * (1.0 + q * (0.5 + q / 6.0));
    }
    return exp(log(numerator) / curve.toe - curve.log_divisor);
}

fn silver_positive(pixel: vec4f, position: vec2f) -> vec4f {
    return vec4f(vec3f(exposure(pixel.r, silver)), pixel.w);
}
