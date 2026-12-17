const Y = vec3f(0.27222872, 0.67408177, 0.05368951);
const CONDITIONING_SCALE = 0.015;

// The same signed/HDR-safe brightness scale conditions and restores colour.
fn magnitude(y: f32) -> f32 {
    let scale = max(abs(y), CONDITIONING_SCALE);
    return scale * length(vec2f(y, CONDITIONING_SCALE) / scale);
}

fn constant_luminance(rb: vec2f) -> vec3f {
    return vec3f(rb.x, -dot(Y.rb, rb) / Y.g, rb.y);
}
