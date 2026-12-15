fn field_node(index: u32) -> vec3f {
    let i = 3u * index;
    return vec3f(field_nodes[i], field_nodes[i + 1u], field_nodes[i + 2u]);
}

fn field_gains_at(source: vec2u) -> vec3f {
    // Subtract in integers so a large source origin cannot swallow the half pixel.
    let offset = vec2f(vec2i(source) - vec2i(field.support.xy)) + vec2f(0.5);
    let uv = offset / vec2f(field.support.zw);
    let last = field.grid.xy - vec2u(1u);
    let position = clamp(uv, vec2f(0.0), vec2f(1.0)) * vec2f(last);
    let cell = min(vec2u(position), last - vec2u(1u));
    var padded = cell + vec2u(1u);
    var fraction = position - vec2f(cell);

    // The outer ring stores the limiting gains. Match FlatField::gain's falloff.
    let before = uv < vec2f(0.0);
    let after = uv > vec2f(1.0);
    if any(before) || any(after) {
        let distance = max(-uv, uv - vec2f(1.0));
        let weight = vec2f(1.0) / (vec2f(1.0) + max(distance, vec2f(0.0)) * f32(field.grid.w));
        padded = select(padded, vec2u(0u), before);
        padded = select(padded, field.grid.xy, after);
        fraction = select(fraction, weight, before);
        fraction = select(fraction, vec2f(1.0) - weight, after);
    }
    let stride = field.grid.x + 2u;
    let start = padded.y * stride + padded.x;
    let a = mix(field_node(start), field_node(start + 1u), fraction.x);
    let b = mix(field_node(start + stride), field_node(start + stride + 1u), fraction.x);
    return mix(a, b, fraction.y);
}

fn camera_light_at(codes: vec3f, source: vec2u) -> vec3f {
    let normalized = codes / 65535.0;
    if field.grid.z == 0u {
        return normalized;
    }
    return normalized * field_gains_at(source);
}
