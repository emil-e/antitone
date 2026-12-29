struct Sensor {
    input: vec4u,
    output: vec4u,
    origin: vec2u,
    period: vec2u,
    columns: u32,
    rows: u32,
    response: u32,
    entries: u32,
}
@group(0) @binding(0)
var<uniform> sensor: Sensor;
@group(0) @binding(1)
var<storage, read> recorded: array<vec4f>;
@group(0) @binding(2)
var<storage, read_write> light: array<vec4f>;
@group(0) @binding(3)
var<storage, read> table: array<f32>;

fn codes(p: vec2u) -> vec4f {
    let cell = p - sensor.input.xy;
    return recorded[cell.y * sensor.input.z + cell.x];
}

// x is unbalanced light. The sign of the local clipping level in y records
// actual saturation before optical gain, even if the resulting light is dim.
fn calibrate(code: f32, p: vec2u, plane: u32, planes: u32) -> vec2f {
    let phase = p % sensor.period;
    let base = 4u * ((phase.y * sensor.period.x + phase.x) * planes + plane);
    var black = table[base];
    if sensor.columns != 0u {
        black += table[sensor.columns + p.x];
    }
    if sensor.rows != 0u {
        black += table[sensor.rows + p.y];
    }
    let scale = table[base + 1u] * gain_at(p, plane);
    let limit = (table[base + 2u] - black) * table[base + 3u];
    var value = code;
    if sensor.entries != 0u {
        value = table[sensor.response + min(u32(code), sensor.entries - 1u)];
    }
    let signal = value - black;
    let threshold = limit * scale;
    return vec2f(signal * scale, select(threshold, -threshold, signal >= limit));
}

@compute @workgroup_size(64)
fn mosaic(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let i = id.x + id.y * n.x * 64u;
    if i >= sensor.output.z * sensor.output.w {
        return;
    }
    let p = sensor.output.xy + vec2u(i % sensor.output.z, i / sensor.output.z);
    let site = p + sensor.origin;
    let code = codes(site / 2u)[(site.x & 1u) + 2u * (site.y & 1u)];
    light[i] = vec4f(calibrate(code, p, 0u, 1u), 0., 0.);
}

@compute @workgroup_size(64)
fn camera_rgb(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let i = id.x + id.y * n.x * 64u;
    if i >= sensor.output.z * sensor.output.w {
        return;
    }
    let p = sensor.output.xy + vec2u(i % sensor.output.z, i / sensor.output.z);
    let raw = codes(p + sensor.origin);
    var rgb = vec3f();
    for(var c = 0u; c < 3u; c++) {
        rgb[c] = calibrate(raw[c], p, c, 3u).x;
    }
    light[i] = vec4f(rgb, 0.);
}
