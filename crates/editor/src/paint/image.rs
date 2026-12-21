//! Connect mapped GPU images to an egui paint callback.

use antitone::geometry::TextureMapping;
use antitone::gpu::submission::Queue;
use antitone::rendering::preview::{CameraCalculation, DisplayTexture, Draw, Presentation};
use antitone::rendering::preview::{DisplayFrame, FrameDraw, PaintedFrame};
use antitone::{Error, evaluation::Value};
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
    Calculation {
        draw: Draw,
        camera: Arc<CameraCalculation>,
        root: Value,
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

    pub fn camera_calculation(
        presentation: &Presentation,
        camera: Arc<CameraCalculation>,
        root: Value,
        mapping: impl Into<TextureMapping>,
    ) -> Result<Self, Error> {
        camera.require_calculation(&root)?;
        Ok(Self(Image::Calculation {
            draw: camera.texture().draw(presentation, mapping.into())?,
            camera,
            root,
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

    #[doc(hidden)]
    pub fn prepare_frame(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        match &self.0 {
            Image::Finished(_) => {}

            Image::Frame {
                binding,
                queue,
                context,
                ..
            } => {
                let context = context.clone();
                binding.prepare(device, queue, &move || context.request_repaint());
            }
            Image::Calculation { camera, root, .. } => {
                camera
                    .prepare_calculation(device, encoder, root)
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
        match &self.0 {
            Image::Finished(draw) | Image::Calculation { draw, .. } => draw.paint(pass),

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
