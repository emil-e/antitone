@group(0) @binding(4)
var<storage, read> gain_maps: array<u32>;

fn gain_pair(i: u32) -> vec2u {
    return vec2u(gain_maps[i], gain_maps[i + 1u]);
}

fn gain_at(p: vec2u, plane: u32) -> f32 {
    let position = (vec2f(p) + 0.5) / vec2f(gain_pair(0u));
    var gain = 1.;
    var base = 4u;
    for(var m = 0u; m < gain_maps[2]; m++) {
        let low = gain_pair(base);
        let high = gain_pair(base + 2u);
        let pitch = gain_pair(base + 4u);
        let size = gain_pair(base + 6u);
        let first = gain_maps[base + 8u];
        let count = gain_maps[base + 9u];
        let planes = gain_maps[base + 10u];
        if plane >= first && plane - first < count && all(p >= low) && all(p < high)
            && all((p - low) % pitch == vec2u(0)) {
            let origin = bitcast<vec2f>(gain_pair(base + 12u));
            let spacing = bitcast<vec2f>(gain_pair(base + 14u));
            let uv = clamp((position - origin) / spacing, vec2f(0.), vec2f(size - 1u));
            let a = vec2u(uv);
            let b = min(a + 1u, size - 1u);
            let weight = fract(uv);
            let start = base + 16u + min(plane, planes - 1u);
            let top = start + a.y * size.x * planes;
            let bottom = start + b.y * size.x * planes;
            let left = a.x * planes;
            let right = b.x * planes;
            let t = mix(
                    bitcast<f32>(gain_maps[top + left]),
                    bitcast<f32>(gain_maps[top + right]),
                    weight.x,
                );
            let s = mix(
                    bitcast<f32>(gain_maps[bottom + left]),
                    bitcast<f32>(gain_maps[bottom + right]),
                    weight.x,
                );
            gain *= mix(t, s, weight.y);
        }
        base += 16u + size.x * size.y * planes;
    }
    return gain;
}
