@group(0) @binding(0)
var image: texture_2d<f32>;

fn image_size() -> vec2u {
    return textureDimensions(image);
}

fn image_pixel(xy: vec2u) -> vec4f {
    return textureLoad(image, vec2i(xy), 0);
}
