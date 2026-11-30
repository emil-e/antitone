const AP1_X = vec3f(0.66245418, 0.13400421, 0.15618769);
const AP1_Y = vec3f(0.27222872, 0.67408177, 0.05368951);
const AP1_Z = vec3f(-0.00557465, 0.00406073, 1.01033910);

fn lab_root(v: f32) -> f32 {
    if v > 216.0 / 24389.0 {
        return pow(v, 1.0 / 3.0);
    }
    return v * (841.0 / 108.0) + 4.0 / 29.0;
}

fn lab_colour(p: vec2i, position: vec2f, source: vec4f) -> vec4f {
    // CIELAB with the AP1 white. The linear extension keeps signed light.
    let fx = lab_root(dot(AP1_X, source.rgb) / 0.95264607);
    let fy = lab_root(dot(AP1_Y, source.rgb));
    let fz = lab_root(dot(AP1_Z, source.rgb) / 1.00882518);
    return vec4f(500.0 * (fx - fy), 200.0 * (fy - fz), fy, source.w);
}
