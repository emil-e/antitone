@group(0) @binding(4)
var<uniform> camera_luminance: vec4f;

fn native_response(pixel: vec4f, position: vec2f) -> vec4f {
    if parameters.stage == STAGE_DIGITAL {
        return vec4f(pixel.rgb, 0.0);
    }
    return vec4f(invert_negative(pixel.rgb), 0.0);
}

fn native_negative(pixel: vec4f, position: vec2f) -> vec4f {
    let rgb = invert_negative(pixel.rgb);
    if dot(camera_luminance.xyz, rgb) <= 0.0 {
        return vec4f(0.0);
    }
    return vec4f(rgb, 0.0);
}
