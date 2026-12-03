use crate::render_fixture::RenderFixture;
use std::sync::Arc;

#[cfg(all(feature = "raw", feature = "project"))]
pub(crate) mod block_readback;
#[cfg(all(feature = "raw", feature = "project"))]
mod evaluation_cases;
#[cfg(all(feature = "raw", feature = "project"))]
pub(crate) mod evaluation_reference;
#[cfg(all(feature = "raw", feature = "project"))]
pub(crate) mod pixel_comparison;
#[cfg(all(feature = "raw", feature = "project"))]
mod resident_camera;

pub(crate) fn render_context() -> (
    wgpu::Device,
    crate::gpu::submission::Queue,
    Arc<RenderFixture>,
) {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = RenderFixture::new(&device, &queue).await.unwrap();
        (device, queue, renderer)
    })
}
