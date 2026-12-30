//! GPU resources for preview calculations, frames, and target-linear textures.

use crate::Error;
use crate::geometry::TextureMapping;
use crate::gpu::allocation::DeviceAllocationExt;
use crate::rendering::OutputTarget;

mod calculation;
mod presentation;
#[cfg(all(feature = "raw", feature = "project"))]
mod renderer;
#[cfg(all(feature = "raw", feature = "project"))]
mod source_proxies;
#[cfg(all(feature = "raw", feature = "project"))]
pub use source_proxies::{GpuSourceProxies, GpuSourceProxy};
#[cfg(all(feature = "raw", feature = "project"))]
mod view;

#[cfg(all(feature = "raw", feature = "project"))]
pub use crate::{
    photographic::graph::{composition::TreatmentIssue, request::PhotographRequest},
    refinement::ViewRequest as OriginalViewRequest,
};
pub use calculation::CameraCalculation;
pub use presentation::{Draw, Presentation};
#[cfg(all(feature = "raw", feature = "project"))]
pub use renderer::{
    FinishedThumbnail, PreviewRenderer, ThumbnailCalculation, ViewImages, ViewWork,
};
#[cfg(all(feature = "raw", feature = "project"))]
pub use view::{DisplayFrame, FrameDraw, PaintedFrame, ViewCompositor};

#[cfg(all(
    test,
    feature = "raw",
    feature = "project",
    feature = "export",
    target_os = "macos"
))]
pub(crate) use view::PreparedRaster;

#[cfg(all(test, feature = "raw", feature = "project"))]
mod film_tests;
#[cfg(test)]
pub(crate) mod readback;

/// Target-linear output storage, independent of how its pixels are produced.
pub struct DisplayTexture {
    pub linear: wgpu::Texture,
    target: OutputTarget,
    bindings: std::sync::Mutex<presentation::Bindings>,
}

impl DisplayTexture {
    pub async fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        target: OutputTarget,
    ) -> Result<Self, Error> {
        width
            .checked_mul(height)
            .filter(|n| *n > 0)
            .ok_or(Error::InvalidParameter("invalid GPU image dimensions"))?;
        if width > device.limits().max_texture_dimension_2d
            || height > device.limits().max_texture_dimension_2d
        {
            return Err(Error::Gpu("preview image exceeds GPU limits".into()));
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let linear = device.try_create_texture(&wgpu::TextureDescriptor {
            label: Some("linear target RGB, before presentation"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })?;
        if let Some(error) = scope.pop().await {
            return Err(Error::Gpu(error.to_string()));
        }
        Ok(Self::from_texture(linear, target))
    }

    fn from_delivery(
        image: &crate::evaluation::GpuImage,
        target: OutputTarget,
    ) -> std::sync::Arc<Self> {
        let texture = image.texture().expect("display request includes a texture");
        std::sync::Arc::new(Self::from_texture(texture.clone(), target))
    }

    fn from_texture(linear: wgpu::Texture, target: OutputTarget) -> Self {
        Self {
            linear,
            target,
            bindings: Default::default(),
        }
    }

    pub fn size(&self) -> [u32; 2] {
        [self.linear.width(), self.linear.height()]
    }

    pub fn target(&self) -> OutputTarget {
        self.target
    }

    pub fn draw(
        &self,
        presentation: &Presentation,
        mapping: TextureMapping,
    ) -> Result<Draw, Error> {
        self.bindings
            .lock()
            .unwrap()
            .prepare(presentation, &self.linear, self.target(), mapping)
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    pub(crate) fn retained_mapping(&self) -> TextureMapping {
        self.bindings.lock().unwrap().retained_mapping()
    }
}
