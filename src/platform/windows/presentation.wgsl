// The float composite is signed, encoded extended sRGB. SDR copies it as-is;
// scRGB decodes it and converts relative SDR-white units to 80-nit units.

@group(0) @binding(0)
var source: texture_2d<f32>;

@group(0) @binding(1)
var<uniform> sdr_white_scale: f32;

struct VertexOutput {
    @builtin(position) position: vec4f,
}

@vertex
fn vs(@builtin(vertex_index) index: u32) -> VertexOutput {
    let positions = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return VertexOutput(vec4f(positions[index], 0.0, 1.0));
}

@fragment
fn fs(input: VertexOutput) -> @location(0) vec4f {
    // Load by pixel coordinate so the copy keeps the staging orientation unchanged.
    return textureLoad(source, vec2i(input.position.xy), 0);
}

@fragment
fn fs_sc_rgb(input: VertexOutput) -> @location(0) vec4f {
    let pixel = textureLoad(source, vec2i(input.position.xy), 0);
    let a = abs(pixel.rgb);
    let linear = select(pow((a + 0.055) / 1.055, vec3f(2.4)), a / 12.92, a <= vec3f(0.04045));
    return vec4f(sign(pixel.rgb) * linear * sdr_white_scale, pixel.a);
}
