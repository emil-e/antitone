//! Connect scope reductions to egui's paint and repaint lifecycle.

use crate::Error;
use crate::evaluation::Value;
use crate::frame_raster::FrameRaster;
#[cfg(feature = "editor")]
use crate::geometry::TextureMapping;
#[cfg(feature = "editor")]
use crate::gpu::submission::Queue;
use crate::gpu_scopes::{GpuScopes, ScopeRequest};
use crate::looks::LutChain;
use crate::photographic::parameters::ProcessingParameters;
#[cfg(test)]
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::preview::CameraCalculation;
#[cfg(feature = "editor")]
use crate::rendering::preview::view::DisplayFrame;
use crate::scopes::Settings;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct ScopePaint {
    gpu: Arc<GpuScopes>,
    request: ScopeRequest,
    context: egui::Context,
    group: Mutex<Option<wgpu::BindGroup>>,
}

impl ScopePaint {
    fn for_request(gpu: Arc<GpuScopes>, request: ScopeRequest, context: egui::Context) -> Self {
        Self {
            gpu,
            request,
            context,
            group: Mutex::new(None),
        }
    }

    #[cfg(feature = "editor")]
    pub(crate) fn mapped_rendered(
        gpu: Arc<GpuScopes>,
        view: Arc<DisplayFrame>,
        frame: FrameRaster,
        mapping: TextureMapping,
        settings: Settings,
        queue: Queue,
        context: egui::Context,
    ) -> Self {
        Self::for_request(
            gpu,
            ScopeRequest::display_frame(view, frame, mapping, settings, queue),
            context,
        )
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

    #[cfg(test)]
    pub(crate) fn with_processing(
        gpu: Arc<GpuScopes>,
        image: Arc<CameraCalculation>,
        processing: AuthoredPhotograph,
        frame: FrameRaster,
        settings: Settings,
        context: egui::Context,
    ) -> Result<Self, Error> {
        let calculation = image.legacy_calculation(&processing)?;
        Self::with_calculation(
            gpu,
            image,
            (calculation, processing.luts().clone()),
            frame,
            settings,
            context,
        )
    }

    #[doc(hidden)]
    pub fn prepare_frame(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let context = self.context.clone();
        let draw = self.gpu.prepare(device, encoder, &self.request, &move || {
            context.request_repaint()
        });
        *self.group.lock().unwrap() = draw.group;
        if draw.poll_again {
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
        if let Some(group) = &*self.group.lock().unwrap() {
            self.gpu.paint(pass, group);
        }
    }
}
