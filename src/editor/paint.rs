//! Connect GPU previews and scopes to the desktop paint callbacks.

use crate::geometry::TextureMapping;
#[cfg(feature = "editor")]
use crate::gpu::submission::Queue;
#[cfg(feature = "editor")]
use crate::rendering::preview::view::DisplayFrame;
use crate::rendering::preview::{CameraCalculation, DisplayTexture, Draw, Presentation};
use crate::{Error, evaluation::Value, looks::LutChain};
use std::sync::Arc;

#[path = "paint/scope.rs"]
mod scope;
pub use scope::ScopePaint;

pub struct ImagePaint {
    draw: Draw,
    preparation: Preparation,
}

enum Preparation {
    None,
    #[cfg(feature = "editor")]
    Frame {
        frame: Arc<DisplayFrame>,
        queue: Queue,
        context: egui::Context,
    },
    Calculation {
        camera: Arc<CameraCalculation>,
        root: Value,
        luts: LutChain,
    },
}

impl ImagePaint {
    pub fn finished_texture(
        presentation: &Presentation,
        texture: &DisplayTexture,
        mapping: impl Into<TextureMapping>,
    ) -> Result<Self, Error> {
        Ok(Self {
            draw: texture.draw(presentation, mapping.into())?,
            preparation: Preparation::None,
        })
    }

    #[cfg(feature = "editor")]
    pub(crate) fn display_frame(
        presentation: &Presentation,
        frame: Arc<DisplayFrame>,
        mapping: TextureMapping,
        queue: Queue,
        context: egui::Context,
    ) -> Result<Self, Error> {
        Ok(Self {
            draw: frame.image.draw(presentation, mapping)?,
            preparation: Preparation::Frame {
                frame,
                queue,
                context,
            },
        })
    }

    pub fn camera_calculation(
        presentation: &Presentation,
        camera: Arc<CameraCalculation>,
        root: Value,
        luts: LutChain,
        mapping: impl Into<TextureMapping>,
    ) -> Result<Self, Error> {
        camera.require_calculation(&root, &luts)?;
        Ok(Self {
            draw: camera.texture().draw(presentation, mapping.into())?,
            preparation: Preparation::Calculation { camera, root, luts },
        })
    }

    #[cfg(all(test, feature = "editor"))]
    pub(crate) fn texture_mapping(&self) -> TextureMapping {
        self.draw.mapping()
    }

    #[cfg(all(test, feature = "editor"))]
    pub(crate) fn view_frame(&self) -> Option<crate::frame_raster::FrameRaster> {
        self.displayed().map(|(frame, _)| frame.spec.frame())
    }

    #[cfg(feature = "editor")]
    pub(crate) fn displayed(&self) -> Option<(Arc<DisplayFrame>, TextureMapping)> {
        match &self.preparation {
            Preparation::Frame { frame, .. } => Some((frame.clone(), self.draw.mapping())),
            _ => None,
        }
    }

    #[doc(hidden)]
    pub fn prepare_frame(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        match &self.preparation {
            Preparation::None => {}
            #[cfg(feature = "editor")]
            Preparation::Frame {
                frame,
                queue,
                context,
            } => {
                let context = context.clone();
                frame.ensure_submitted(device, queue, &move || context.request_repaint());
            }
            Preparation::Calculation { camera, root, luts } => {
                camera
                    .prepare_calculation(device, encoder, root, luts)
                    .expect("validated rendering resources");
            }
        }
    }
}

impl egui_wgpu::CallbackTrait for ImagePaint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        self.prepare_frame(device, encoder);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        self.draw.paint(pass);
    }
}
