// Characteristic and tangent tail, balance, then the paired K bases.
@group(0) @binding(1)
var<uniform> film: array<vec4f, 9>;

fn balance_density(pixel: vec4f, position: vec2f) -> vec4f {
    return vec4f(pixel.rgb / film[2].rgb, pixel.w);
}

fn separate_records(pixel: vec4f, position: vec2f) -> vec4f {
    let separation = mat3x3f(
            film[3].xyz,
            film[4].xyz,
            film[5].xyz,
        );
    return vec4f(max(separation * pixel.rgb, vec3f(0.0)), pixel.w);
}

fn colour_exposures(pixel: vec4f, position: vec2f) -> vec4f {
    let shape = film[0];
    let tail = film[1];
    let curve = Characteristic(shape.x, shape.y, shape.z, shape.w, tail.x, tail.y, tail.z);
    return vec4f(
            exposure(pixel.r, curve),
            exposure(pixel.g, curve),
            exposure(pixel.b, curve),
            pixel.w,
        );
}

fn records_to_ap1(pixel: vec4f, position: vec2f) -> vec4f {
    let to_ap1 = mat3x3f(
            film[6].xyz,
            film[7].xyz,
            film[8].xyz,
        );
    return vec4f(to_ap1 * pixel.rgb, pixel.w);
}
