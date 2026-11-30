struct Parameters {
    bounds: vec4i,
    shape: vec4f,
}

const AP1_Y = vec3f(0.27222872, 0.67408177, 0.05368951);
const X_TO_AP1 = vec3f(1.64102338, -0.66366286, 0.01172189);
const Z_TO_AP1 = vec3f(-0.23642470, 0.01675635, 0.98839486);

fn linear_light(f: f32) -> f32 {
    if f > 6.0 / 29.0 {
        return f * f * f;
    }
    return (f - 4.0 / 29.0) * (108.0 / 841.0);
}

fn guide(p: vec2i, parameters: Parameters) -> vec2f {
    let q = clamp(p, parameters.bounds.xy, parameters.bounds.zw - vec2i(1));
    let blend = parameters.shape.x;
    if blend == 1.0 {
        return input_3(q).xy;
    }
    return mix(input_2(q).xy, input_3(q).xy, blend);
}

fn pixel(p: vec2i, position: vec2f, base: vec4f, colour: vec4f, parameters: Parameters) -> vec4f {
    let x = vec2i(1, 0);
    let y = vec2i(0, 1);
    let dx = (guide(p + x, parameters) - guide(p - x, parameters)) * (0.5 * parameters.shape.z);
    let dy = (guide(p + y, parameters) - guide(p - y, parameters)) * (0.5 * parameters.shape.w);
    let protect = smoothstep(1.0, 2.5, sqrt(dot(dx, dx) + dot(dy, dy)));
    let filtered = mix(colour.xy, guide(p, parameters), parameters.shape.y * (1.0 - protect));

    // Map only the X/Z change at the unchanged Lab lightness back to AP1.
    let fy = colour.z;
    let delta_x = 0.95264607
        * (linear_light(fy + filtered.x / 500.0) - linear_light(fy + colour.x / 500.0));
    let delta_z = 1.00882518
        * (linear_light(fy - filtered.y / 200.0) - linear_light(fy - colour.y / 200.0));
    let change = X_TO_AP1 * delta_x + Z_TO_AP1 * delta_z;
    return vec4f(base.rgb + change - vec3f(dot(AP1_Y, change)), base.w);
}
