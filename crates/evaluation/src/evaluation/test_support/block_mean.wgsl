struct Geometry {
    origins: vec4i,
    size: vec4i,
}

fn pixel(p: vec2i, position: vec2f, geometry: Geometry) -> vec4f {
    let size = geometry.size.xy;
    let start = geometry.origins.xy + (p - geometry.origins.zw) * size;
    let base = input_0(start).rgb;
    var delta = vec3f(0.0);
    var flags = 0u;
    for(var y = 0; y < size.y; y++) {
        for(var x = 0; x < size.x; x++) {
            let sample = input_0(start + vec2i(x, y));
            delta += sample.rgb - base;
            flags |= u32(sample.a);
        }
    }
    return vec4f(base + delta / f32(size.x * size.y), f32(flags));
}
