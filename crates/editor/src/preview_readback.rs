use crate::{
    geometry::TextureMapping,
    gpu::submission::Queue,
    rendering::preview::{DisplayFrame, Presentation},
};
use std::sync::Arc;

#[path = "../../core/src/rendering/preview/readback.rs"]
mod pixels;

pub(crate) use pixels::image_pixels;

pub(crate) fn frame_pixels(
    device: &wgpu::Device,
    queue: &Queue,
    frame: &Arc<DisplayFrame>,
) -> Vec<[f32; 4]> {
    let presentation = pollster::block_on(Presentation::new(device)).unwrap();
    let draw = frame.bind(&presentation, TextureMapping::IDENTITY).unwrap();
    draw.prepare(device, queue, &|| {});
    image_pixels(device, queue, frame.texture())
}
