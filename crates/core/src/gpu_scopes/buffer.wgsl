@group(0) @binding(0)
var<storage, read> image: array<vec4f>;
@group(0) @binding(4)
var<uniform> layout_info: vec4u;

fn image_size() -> vec2u {
    return layout_info.xy;
}

fn image_pixel(xy: vec2u) -> vec4f {
    return attachment_pixel(image[xy.y * layout_info.x + xy.x], layout_info.z);
}
