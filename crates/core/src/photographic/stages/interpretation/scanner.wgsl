// Base light followed by the linear and bend columns of the scanner fit.
@group(0) @binding(1)
var<uniform> acquisition: array<vec4f, 7>;

fn colour_density(pixel: vec4f, position: vec2f) -> vec4f {
    let reference = acquisition[0];
    return vec4f(
            optical_density(pixel.r, reference.r),
            optical_density(pixel.g, reference.g),
            optical_density(pixel.b, reference.b),
            pixel.w,
        );
}

fn characterize(pixel: vec4f, position: vec2f) -> vec4f {
    let linear = mat3x3f(
            acquisition[1].xyz,
            acquisition[2].xyz,
            acquisition[3].xyz,
        );
    let bend = mat3x3f(
            acquisition[4].xyz,
            acquisition[5].xyz,
            acquisition[6].xyz,
        );
    let rate_squared = acquisition[1].w;
    let q = linear * pixel.xyz;
    let chroma = q - vec3f(dot(q, vec3f(1.0 / 3.0)));
    let r2 = rate_squared * dot(chroma, chroma);
    let x = q.r - q.g;
    let y = q.b - q.g;
    let correction = bend * vec3f(x * x, x * y, y * y) / sqrt(sqrt(1.0 + r2 * r2));
    return vec4f(q + correction, pixel.w);
}
