@group(0) @binding(0)
var<storage, read> linear: array<vec4f>;
@group(0) @binding(1)
var<storage, read_write> encoded: array<u32>;
struct Parameters {
    count: u32,
    peak: f32,
    use_pq: u32,
    max_code: u32,
}

@group(0) @binding(2)
var<uniform> parameters: Parameters;

fn transfer(value: f32) -> f32 {
    if parameters.use_pq != 0u {
        // One display-linear unit is 100 nits; PQ's scale is always 10,000 nits.
        let power = pow(value / 100., 2610. / 16384.);
        // Express the ST 2084 ratio as 1 minus a small term to keep it accurate near white.
        let deficit = (672. / 4096. - (21. / 128.) * power) / (1. + (2392. / 128.) * power);
        return pow(1. - deficit, 2523. / 32.);
    }

    if value <= 0.0031308 {
        return 12.92 * value;
    }
    return 1.055 * pow(value, 1.0 / 2.4) - 0.055;
}

fn quantize(value: f32) -> u32 {
    let magnitude = bitcast<u32>(value) & 0x7fffffffu;
    // NaN has no nearest endpoint. Preserve the other channels and use black for this one.
    let bounded = clamp(select(value, 0.0, magnitude > 0x7f800000u), 0.0, parameters.peak);
    return min(u32(floor(transfer(bounded) * f32(parameters.max_code) + 0.5)), parameters.max_code);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= parameters.count {
        return;
    }
    let pixel = linear[id.x];
    let r = quantize(pixel.r);
    let g = quantize(pixel.g);
    let b = quantize(pixel.b);
    if parameters.max_code == 255u {
        encoded[id.x] = r | (g << 8u) | (b << 16u);
    } else {
        encoded[2u * id.x] = r | (g << 16u);
        encoded[2u * id.x + 1u] = b;
    }
}
