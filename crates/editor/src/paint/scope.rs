//! Connect scope reductions to egui's paint and repaint lifecycle.

use antitone::gpu_scopes::{GpuScopes, ScopeDraw, ScopeRequest};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct ScopePaint {
    gpu: Arc<GpuScopes>,
    request: ScopeRequest,
    context: egui::Context,
    draw: Mutex<Option<ScopeDraw>>,
}

impl ScopePaint {
    pub fn for_request(gpu: Arc<GpuScopes>, request: ScopeRequest, context: egui::Context) -> Self {
        Self {
            gpu,
            request,
            context,
            draw: Mutex::new(None),
        }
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
