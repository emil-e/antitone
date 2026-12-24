fn encode(v: f32) -> f32 {
    if v <= 0.0078125 {
        return 10.5402377416545 * v + 0.0729055341958355;
    }
    return (log2(v) + 9.72) / 17.52;
}
fn decode(v: f32) -> f32 {
    if v <= 0.155251141552511 {
        return (v - 0.0729055341958355) / 10.5402377416545;
    }
    return exp2(v * 17.52 - 9.72);
}
fn at(v: vec3u) -> vec3f {
    return nodes[(v.z * p.dimensions.y + v.y) * p.dimensions.y + v.x].rgb;
}

fn smooth_rgb(value: vec3f) -> vec3f {
    let d = value - p.tone.x;
    let base = value + 0.5 * d * inverseSqrt(0.04 + d * d);
    let ordinate = base + p.tone.y * sqrt(0.01 + value * value);
    let x = (ordinate - p.tone.z) / p.tone.w;
    let chroma = x - (x.r + x.g + x.b) / 3.;
    let direction = chroma * inverseSqrt(0.0036 + dot(chroma, chroma));
    return clamp(x + 0.4 * x * (1. - x) * direction, vec3f(0.), vec3f(1.));
}

fn look_pixel(pixel: vec4f) -> vec4f {
    if pixel.a < 0. {
        return vec4f(0.0, 0.0, 0.0, pixel.a);
    }
    if p.dimensions.w != 0u && (u32(pixel.a) & 8u) == 0u {
        return vec4f(0.0);
    }
    // Clamping nonfinite input could hide it from the display transform or output sink.
    if any((bitcast<vec3u>(pixel.rgb) & vec3u(0x7f800000u)) == vec3u(0x7f800000u)) {
        return pixel;
    }
    let value = clamp(
            vec3f(encode(pixel.r), encode(pixel.g), encode(pixel.b)),
            p.minimum.xyz,
            p.maximum.xyz,
        );
    // Measure from the nearer endpoint so the full grid index doesn't
    // consume the low bits of the fractional coordinate on steep LUTs.
    var low: vec3f;
    var high: vec3f;
    var scale: vec3f;
    if p.tone.w > 0. {
        low = smooth_rgb(value);
        high = 1. - low;
        scale = vec3f(1.);
    } else {
        low = value - p.minimum.xyz;
        high = p.maximum.xyz - value;
        scale = p.reciprocal.xyz;
    }
    let upper = high < low;
    let last = p.dimensions.y - 1u;
    let position = min(low, high) * scale * f32(last);
    let offset = vec3u(position);
    var cell = select(offset, vec3u(last - 1u) - offset, upper);
    let fraction = position - vec3f(offset);
    let f = select(fraction, vec3f(1.) - fraction, upper);
    var order = array<u32, 3>(0u, 1u, 2u);
    if f[order[0]] < f[order[1]] {
        let a = order[0];
        order[0] = order[1];
        order[1] = a;
    }
    if f[order[1]] < f[order[2]] {
        let a = order[1];
        order[1] = order[2];
        order[2] = a;
    }
    if f[order[0]] < f[order[1]] {
        let a = order[0];
        order[0] = order[1];
        order[1] = a;
    }
    let a = f[order[0]];
    let b = f[order[1]];
    let c = f[order[2]];
    var output = at(cell) * (1. - a);
    cell[order[0]] += 1u;
    output += at(cell) * (a - b);
    cell[order[1]] += 1u;
    output += at(cell) * (b - c);
    cell[order[2]] += 1u;
    output += at(cell) * c;
    let linear = vec3f(decode(output.r), decode(output.g), decode(output.b));
    return vec4f(linear, pixel.a);
}
