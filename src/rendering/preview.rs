//! GPU resources for preview calculations, frames, and target-linear textures.

use crate::Error;
#[cfg(feature = "ui")]
use crate::geometry::TextureMapping;
use crate::gpu::allocation::DeviceAllocationExt;
use crate::rendering::OutputTarget;

mod calculation;
#[cfg(all(feature = "raw", feature = "project", any(feature = "editor", test)))]
mod renderer;
#[cfg(all(feature = "raw", feature = "project", any(feature = "editor", test)))]
pub(crate) use renderer::{PreviewRenderer, SampledPreview};
#[cfg(feature = "ui")]
mod presentation;
#[cfg(feature = "editor")]
mod proxy;
#[cfg(all(feature = "raw", feature = "project"))]
pub(crate) mod view;
pub use calculation::CameraCalculation;
#[cfg(feature = "ui")]
pub use presentation::{Draw, Presentation};
#[cfg(feature = "editor")]
pub(crate) use proxy::GpuProxy;
#[cfg(all(test, any(feature = "ui", all(feature = "raw", feature = "project"))))]
mod film_tests;
#[cfg(test)]
pub(crate) mod readback;

/// Target-linear output storage, independent of how its pixels are produced.
pub struct DisplayTexture {
    device_limits: wgpu::Limits,
    pub linear: wgpu::Texture,
    target: OutputTarget,
    #[cfg(feature = "ui")]
    bindings: std::sync::Mutex<presentation::Bindings>,
}

impl DisplayTexture {
    #[cfg(all(test, feature = "editor"))]
    pub(crate) fn device_limits(&self) -> &wgpu::Limits {
        &self.device_limits
    }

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
        Ok(Self {
            device_limits: device.limits(),
            linear,
            target,
            #[cfg(feature = "ui")]
            bindings: Default::default(),
        })
    }

    pub fn size(&self) -> [u32; 2] {
        [self.linear.width(), self.linear.height()]
    }

    pub fn target(&self) -> OutputTarget {
        self.target
    }

    #[cfg(feature = "ui")]
    pub(crate) fn draw(
        &self,
        presentation: &Presentation,
        mapping: TextureMapping,
    ) -> Result<Draw, Error> {
        self.bindings
            .lock()
            .unwrap()
            .prepare(presentation, &self.linear, self.target(), mapping)
    }

    #[cfg(feature = "editor")]
    pub(crate) fn retained_mapping(&self) -> TextureMapping {
        self.bindings.lock().unwrap().retained_mapping()
    }
}
