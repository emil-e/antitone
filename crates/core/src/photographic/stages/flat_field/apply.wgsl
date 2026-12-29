fn original_light(cell: vec2i, position: vec2f, value: vec4f) -> vec4f {
    if value.w < 0.0 {
        return value;
    }
    return vec4f(value.rgb * field_gains_at(vec2u(cell)), 0.0);
}

fn resident_light(cell: vec2i, position: vec2f, value: vec4f) -> vec4f {
    if value.w < 0.0 {
        return value;
    }
    let xy = vec2u(cell);
    let source = source_pixel(field.source, xy.y * field.source.dimensions.x + xy.x);
    return vec4f(value.rgb * field_gains_at(source), 0.0);
}
