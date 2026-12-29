@group(0) @binding(0)
var<uniform> base: vec4f;

fn optical_density(scan: f32, reference: f32) -> f32 {
    if scan >= reference {
        return 0.0;
    }
    if scan <= 0.0 {
        return 38.0;
    }
    let ratio = scan / reference;
    if ratio <= 0.0 {
        return 38.0;
    }
    // A one-ULP difference from base can be lost when rounding scan / reference.
    // For x < 0.00025 the quadratic for -ln(1-x) has relative error below 2.1e-8.
    let difference = reference - scan;
    if ratio > 0.99975 && difference > 0.0 {
        let x = difference / reference;
        return x * (1.0 + 0.5 * x) / 2.302585092994046;
    }
    return clamp(-log(ratio) / 2.302585092994046, 0.0, 38.0);
}

fn silver_density(pixel: vec4f, position: vec2f) -> vec4f {
    // Scale both sums alike if an extreme reference would overflow.
    let scale = select(1.0, 0.25, any(base.rgb > vec3f(8.507059173023462e37)));
    let scan = dot(pixel.rgb, vec3f(scale));
    let reference = dot(base.rgb, vec3f(scale));
    return vec4f(optical_density(scan, reference), 0.0, 0.0, pixel.w);
}
