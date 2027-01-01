fn evaluation_grade_covered(pixel: vec4f) -> bool {
    let mask = grading_context.coverage.x;
    return mask == 0u || (u32(pixel.w) & mask) != 0u;
}

fn evaluation_baseline(pixel: vec4f, position: vec2f) -> vec4f {
    if !evaluation_grade_covered(pixel) {
        return vec4f(0.0);
    }
    let rgb = photographic_post(array<f32, 3>(pixel.r, pixel.g, pixel.b), grading_context.gain.x);
    return vec4f(rgb[0], rgb[1], rgb[2], pixel.w);
}

fn graded_pixel(pixel: vec4f, position: vec2f, first_ev: f32) -> vec4f {
    if !evaluation_grade_covered(pixel) {
        return vec4f(0.0);
    }
    let rgb = colour_adjustment_layers(
            array<f32, 3>(pixel.r, pixel.g, pixel.b),
            position,
            first_ev,
        );
    return vec4f(rgb[0], rgb[1], rgb[2], pixel.w);
}

fn evaluation_adjustments(pixel: vec4f, position: vec2f) -> vec4f {
    return graded_pixel(pixel, position, 0.0);
}

fn evaluation_dynamic_range(
    cell: vec2i,
    position: vec2f,
    pixel: vec4f,
    response: vec4f,
    strengths: vec4f,
) -> vec4f {
    if pixel.w < 0.0 {
        return pixel;
    }
    let stops = response.z;
    // Resolve the direction only after all (including fractional) bands blend.
    var ev = dot(max(response.xy, vec2f(0.0)), strengths.xy);
    // Compress toward grey asymptotically. For distance d and inward shift a,
    // the remaining distance is d² / (d + a), never a flat clip at grey.
    if stops == 0.0 {
        ev = 0.0;
    } else if ev * stops < 0.0 {
        let d = abs(stops);
        ev *= d / (d + abs(ev));
    }
    return graded_pixel(pixel, position, ev);
}
