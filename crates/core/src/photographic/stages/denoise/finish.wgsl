fn pixel(p: vec2i, pos: vec2f, a: vec4f, delta: vec4f, amounts: vec4f) -> vec4f {
    let light = amounts.x;
    let colour = amounts.y;
    var rgb = a.rgb + vec3f(light * delta.w) + colour * delta.rgb;

    // The joint correction carries colour at the fully denoised brightness.
    // Only the extra chroma-only share needs that colour at original brightness.
    if colour > light {
        let y = dot(Y, a.rgb);
        let before = magnitude(y);
        let after = magnitude(y + delta.w);
        let separated = (a.rb - vec2f(y)) + delta.rb;
        let restore = separated * ((before - after) / after);
        rgb += (colour - light) * constant_luminance(restore);
    }
    return vec4f(rgb, a.w);
}
