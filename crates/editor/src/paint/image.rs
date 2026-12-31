//! Connect mapped GPU images to an egui paint callback.

use antitone::Error;
use antitone::geometry::TextureMapping;
use antitone::gpu::submission::Queue;
use antitone::rendering::preview::{DisplayFrame, FrameDraw, PaintedFrame};
use antitone::rendering::preview::{DisplayTexture, Draw, Presentation};
use std::sync::Arc;

pub struct ImagePaint(Image);

enum Image {
    Finished(Draw),

    Frame {
        binding: FrameDraw,
        on_paint: Option<Box<dyn Fn() + Send + Sync>>,
        queue: Queue,
        context: egui::Context,
    },
}

impl ImagePaint {
    pub fn finished_texture(
        presentation: &Presentation,
        texture: &DisplayTexture,
        mapping: impl Into<TextureMapping>,
    ) -> Result<Self, Error> {
        Ok(Self(Image::Finished(
            texture.draw(presentation, mapping.into())?,
        )))
    }

    pub(crate) fn display_frame(
        presentation: &Presentation,
        frame: Arc<DisplayFrame>,
        mapping: TextureMapping,
        queue: Queue,
        context: egui::Context,
    ) -> Result<Self, Error> {
        Ok(Self(Image::Frame {
            binding: frame.bind(presentation, mapping)?,
            on_paint: None,
            queue,
            context,
        }))
    }

    /// Observe the GPU paint callback, not just submission to egui.
    pub(crate) fn on_paint(mut self, callback: impl Fn() + Send + Sync + 'static) -> Self {
        if let Image::Frame { on_paint, .. } = &mut self.0 {
            *on_paint = Some(Box::new(callback));
        }
        self
    }

    pub(crate) fn displayed(&self, size: [u32; 2]) -> Option<PaintedFrame> {
        match &self.0 {
            Image::Frame { binding, .. } => Some(binding.snapshot(size)),
            _ => None,
        }
    }
}

impl egui_wgpu::CallbackTrait for ImagePaint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Image::Frame {
            binding,
            queue,
            context,
            ..
        } = &self.0
        {
            let context = context.clone();
            binding.prepare(device, queue, &move || context.request_repaint());
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        match &self.0 {
            Image::Finished(draw) => draw.paint(pass),

            Image::Frame {
                binding, on_paint, ..
            } => {
                binding.paint(pass);
                if let Some(callback) = on_paint {
                    callback();
                }
            }
        }
    }
}
