alias Prepared = vec4f;
const PAIRED = true;
const STATE_ROWS = 2u;
const X = vec3f(0.66245418, 0.13400421, 0.15618769);
const Z = vec3f(-0.00557465, 0.00406073, 1.01033910);
const X_TO_AP1 = vec3f(1.64102338, -0.66366286, 0.01172189);
const Z_TO_AP1 = vec3f(-0.23642470, 0.01675635, 0.98839486);
const WHITE_X = 0.95264607;
const WHITE_Z = 1.00882518;

fn noise_prior(frequency: f32) -> vec2f {
    let scaled = frequency * p.prior.w;
    let bins = log2(vec3f(scaled) / vec3f(0.032, 0.094, 0.291)) / 1.05;
    // Direction evidence in the hue axes relieves their entire joint prior.
    return vec2f(0.0, dot(p.prior.xyz, exp(-0.5 * bins * bins)));
}

fn observed_power(base: u32, xy: vec2u, z: vec2f) -> f32 {
    // Z = FFT(a + i*b). Its conjugate pairing yields the mean power of the
    // two underlying real signals, even though Z itself is not Hermitian.
    let n = aperture();
    let opposite = ((n - xy.x) % n) * n + (n - xy.y) % n;
    let other = a[base + opposite];
    return 0.25 * (dot(z, z) + dot(other, other));
}

fn lab_f(l: f32) -> f32 {
    if l > 216.0 / 24389.0 {
        return pow(l, 1.0 / 3.0);
    }
    return l * (841.0 / 108.0) + 4.0 / 29.0;
}

fn light(f: f32) -> f32 {
    if f > 6.0 / 29.0 {
        return f * f * f;
    }
    return (f - 4.0 / 29.0) * (108.0 / 841.0);
}

fn prepare_sample(rgb: vec3f) -> Prepared {
    let y = dot(Y, rgb);
    let fy = lab_f(y);
    let fx = lab_f(dot(X, rgb) / WHITE_X);
    let fz = lab_f(dot(Z, rgb) / WHITE_Z);
    let scale = pow(length(vec2f(y, 0.015)) / 0.18, 1.0 / 3.0);
    return vec4f(vec2f(500.0 * (fx - fy), 200.0 * (fy - fz)) / scale, fy, scale);
}

fn components(sample: Prepared) -> vec2f {
    return sample.xy;
}

fn uncondition(index: u32, delta: vec2f) -> vec4f {
    let v = prepared[index];
    let before = v.xy * v.w;
    let after = before + delta * v.w;
    let dx = WHITE_X * (light(v.z + after.x / 500.0) - light(v.z + before.x / 500.0));
    let dz = WHITE_Z * (light(v.z - after.y / 200.0) - light(v.z - before.y / 200.0));
    let change = dx * X_TO_AP1 + dz * Z_TO_AP1;
    return vec4f(change - vec3f(dot(Y, change)), 0.0);
}
