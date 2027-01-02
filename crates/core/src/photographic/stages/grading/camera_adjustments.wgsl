// Camera proxies grade at captured nearest original centres, not footprint centres.
fn camera_grade_position(cell: vec2i) -> vec2f {
    let index = u32(cell.x) + u32(cell.y) * source_coordinates.dimensions.x;
    return vec2f(source_pixel(source_coordinates, index)) + vec2f(0.5);
}

fn camera_adjustments(cell: vec2i, position: vec2f, pixel: vec4f) -> vec4f {
    if pixel.w < 0.0 {
        return pixel;
    }
    return evaluation_adjustments(pixel, camera_grade_position(cell));
}

fn camera_dynamic_range(
    cell: vec2i,
    position: vec2f,
    pixel: vec4f,
    response: vec4f,
    strengths: vec4f,
) -> vec4f {
    return evaluation_dynamic_range(cell, camera_grade_position(cell), pixel, response, strengths);
}
