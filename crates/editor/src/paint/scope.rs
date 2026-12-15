//! Connect scope reductions to egui's paint and repaint lifecycle.

use antitone::{
    Error,
    colour_treatments::LutChain,
    evaluation::Value,
    frame_raster::FrameRaster,
    gpu_scopes::{GpuScopes, ScopeDraw, ScopeRequest},
    photographic::parameters::ProcessingParameters,
    rendering::preview::CameraCalculation,
    scopes::Settings,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct ScopePaint {
    gpu: Arc<GpuScopes>,
    request: ScopeRequest,
    context: egui::Context,
    draw: Mutex<Option<ScopeDraw>>,
}

impl ScopePaint {
    pub(crate) fn for_request(
        gpu: Arc<GpuScopes>,
        request: ScopeRequest,
        context: egui::Context,
    ) -> Self {
        Self {
            gpu,
            request,
            context,
            draw: Mutex::new(None),
        }
    }

    pub fn new(
        gpu: Arc<GpuScopes>,
        image: Arc<CameraCalculation>,
        parameters: ProcessingParameters,
        frame: FrameRaster,
        settings: Settings,
        context: egui::Context,
    ) -> Self {
        let calculation = image
            .inspection(parameters, None)
            .and_then(|prefix| image.output(prefix, &Default::default()))
            .expect("admitted source-view transform");
        Self::with_calculation(
            gpu,
            image,
            (calculation, Default::default()),
            frame,
            settings,
            context,
        )
        .expect("admitted source-view storage")
    }

    pub fn with_calculation(
        gpu: Arc<GpuScopes>,
        image: Arc<CameraCalculation>,
        calculation: (Value, LutChain),
        frame: FrameRaster,
        settings: Settings,
        context: egui::Context,
    ) -> Result<Self, Error> {
        let request = ScopeRequest::camera(image, calculation, frame, settings)?;
        Ok(Self::for_request(gpu, request, context))
    }

    #[doc(hidden)]
    pub fn prepare_frame(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let context = self.context.clone();
        let draw = self.gpu.prepare(device, encoder, &self.request, &move || {
            context.request_repaint()
        });
        let poll_again = draw.poll_again();
        *self.draw.lock().unwrap() = Some(draw);
        if poll_again {
            self.context
                .request_repaint_after(Duration::from_millis(16));
        }
    }
}

impl egui_wgpu::CallbackTrait for ScopePaint {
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
        if let Some(draw) = &*self.draw.lock().unwrap() {
            draw.paint(pass);
        }
    }
}
