fn attachment_pixel(value: vec4f, masked: u32) -> vec4f {
    if value.w < 0.0 {
        return value;
    }
    if masked != 0u && (u32(value.w) & 8u) == 0u {
        return vec4f(0.0);
    }
    return vec4f(value.rgb, 1.0);
}
