fn linear_to_ap1(pixel: vec4f, position: vec2f) -> vec4f {
    let rgb = matrix_product(camera_matrix.columns, array<f32, 3>(pixel.r, pixel.g, pixel.b));
    return vec4f(rgb[0], rgb[1], rgb[2], pixel.w);
}

fn inspect_camera(pixel: vec4f, position: vec2f) -> vec4f {
    let working = linear_to_ap1(pixel, position);
    let rgb = photographic_post(array<f32, 3>(working.r, working.g, working.b), 1.0);
    return vec4f(rgb[0], rgb[1], rgb[2], pixel.w);
}
