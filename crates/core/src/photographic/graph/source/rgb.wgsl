fn rgb_source(cell: vec2i, position: vec2f, red: vec4f, green: vec4f, blue: vec4f) -> vec4f {
    return vec4f(red.r + red.g + red.b, green.r + green.g + green.b, blue.r + blue.g + blue.b, 0.);
}
