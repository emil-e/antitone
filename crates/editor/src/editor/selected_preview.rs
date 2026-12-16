use super::*;
use egui_wgpu::CallbackTrait;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct SelectionTiming {
    pub source: Option<SourceId>,
    pub started: std::time::Instant,
    pending_painted: AtomicBool,
    ready_painted: AtomicBool,
}

impl SelectionTiming {
    #[cfg(test)]
    pub(super) fn pending_was_painted(&self) -> bool {
        self.pending_painted.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn ready_was_painted(&self) -> bool {
        self.ready_painted.load(Ordering::Relaxed)
    }

    pub fn new(source: Option<SourceId>, started: std::time::Instant) -> Self {
        Self {
            source,
            started,
            pending_painted: AtomicBool::new(false),
            ready_painted: AtomicBool::new(false),
        }
    }
}

pub(super) struct SelectionPaint {
    image: ImagePaint,
    timing: Option<Arc<SelectionTiming>>,
    cached_proxy: bool,
}

impl SelectionPaint {
    pub fn new(
        image: ImagePaint,
        timing: Option<Arc<SelectionTiming>>,
        cached_proxy: bool,
    ) -> Self {
        Self {
            image,
            timing,
            cached_proxy,
        }
    }

    pub(super) fn displayed(
        &self,
        size: [u32; 2],
    ) -> Option<crate::rendering::preview::PaintedFrame> {
        self.image.displayed(size)
    }
}

impl CallbackTrait for SelectionPaint {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        self.image.prepare_frame(device, encoder);
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        self.image.paint(info, pass, resources);

        if let Some(timing) = &self.timing {
            let painted = if self.cached_proxy {
                &timing.pending_painted
            } else {
                &timing.ready_painted
            };
            if !painted.swap(true, Ordering::Relaxed) {
                log::debug!(
                    source_id = timing.source.map(|source| source.0),
                    stage = if self.cached_proxy { "pending" } else { "ready" },
                    boundary = "paint_callback",
                    elapsed_ms = timing.started.elapsed().as_secs_f64() * 1000.;
                    "selected_switch"
                );
            }
        }
    }
}

impl Editor {
    pub(super) fn validate_pending_preview(&mut self) {
        if self
            .document
            .visit
            .pending_preview
            .as_ref()
            .is_some_and(|preview| {
                !preview.current_source(&self.document, self.document.visit.current_source)
            })
        {
            self.document.visit.pending_preview = None;
            self.document.visit.canvas.preview.clear();
        }
    }

    pub(super) fn selected_canvas_area(&self) -> Option<Rect> {
        let visit = &self.document.visit;
        visit
            .canvas
            .ready
            .as_ref()
            .map(|ready| ready.area())
            .or_else(|| visit.pending_preview.as_ref().map(|preview| preview.area()))
    }
}
