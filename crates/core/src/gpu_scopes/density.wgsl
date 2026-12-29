fn density(count: u32, total: u32, scale: f32) -> f32 {
    return clamp(log2(1. + f32(count) / max(f32(total), 1.) * scale) * .18, 0., 1.);
}

fn vector_trace(count: u32, total: u32, gain: f32) -> vec3f {
    // Amplification shrinks chroma bin area by gain²; display density, not bin occupancy.
    return vec3f(.93, .96, 1.) * density(count, total, 10000. * gain * gain);
}
