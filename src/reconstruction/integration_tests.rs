//! Reconstruction exercised through the real image evaluator and GPU backend.

pub(crate) mod evaluation_boundaries;
mod limits;
mod nested;
mod resident;
mod slices;
pub(crate) mod streaming;

use crate::evaluation::{
    CachePolicy, Context, Evaluation, Image, ImageBacking, ImageFormat, ImageLayout, Region,
    Tiling, Value,
};
use crate::evaluation_gpu::read_rgba32f as read_buffer;
use crate::gpu::submission::Queue;

pub(super) fn test_context() -> (Context, Queue) {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    (context, queue)
}

fn request(context: &Context, value: Value, tile: [u32; 2]) -> Evaluation {
    let domain = value.domain();
    context
        .request(
            value,
            Region {
                bounds: domain.finite().unwrap(),
                grid: domain.grid,
            },
            Tiling { tile },
        )
        .unwrap()
        .without_retention()
}

pub(super) fn read_pixels(
    context: &Context,
    queue: &Queue,
    root: Value,
    tile: [u32; 2],
) -> Vec<[f32; 4]> {
    let evaluation = request(context, root, tile);
    let bounds = evaluation.region().bounds;
    let mut result = vec![[f32::NAN; 4]; bounds.width as usize * bounds.height as usize];
    context
        .read(
            queue,
            &evaluation,
            || false,
            |block, pixels| {
                assert!(bounds.contains_region(block));
                assert!(block.width <= tile[0] && block.height <= tile[1]);
                assert_eq!(pixels.len(), block.width as usize * block.height as usize);
                for (row, pixels) in pixels.chunks_exact(block.width as usize).enumerate() {
                    let start = bounds.index([block.x, block.y + row as i32]);
                    result[start..start + pixels.len()].copy_from_slice(pixels);
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    result
}

fn materialize(
    context: &Context,
    queue: &Queue,
    evaluation: Evaluation,
    backing: ImageBacking,
) -> Image<ImageLayout> {
    pollster::block_on(
        context
            .materialize(
                queue,
                &context.materializations(),
                evaluation,
                ImageFormat::Rgba32Float,
                backing,
            )
            .unwrap(),
    )
    .unwrap()
}
