@group(0) @binding(32)
var<storage, read> supplied_working: array<vec4f>;
@group(0) @binding(33)
var supplied_texture: texture_2d<f32>;
@group(0) @binding(34)
var<uniform> supplied_parameters: vec4u;

fn supplied_sample(p: vec2i) -> vec4f {
    let original = supplied_working[u32(p.y) * supplied_parameters.x + u32(p.x)];
    var value = original;
    if supplied_parameters.y != 0u {
        value = textureLoad(supplied_texture, p, 0);
    }

    // The displayed fixture's working precursor still determines its validity.
    if !all(abs(original.rgb) <= vec3f(3.402823e38)) || !all(abs(value.rgb) <= vec3f(3.402823e38)) {
        return vec4f(0.0, 0.0, 0.0, -1.0);
    }
    if original.w < 0.0 || value.w < 0.0 {
        return vec4f(0.0, 0.0, 0.0, min(original.w, value.w));
    }
    return value;
}
