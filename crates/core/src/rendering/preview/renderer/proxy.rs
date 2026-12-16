//! Immutable camera samples and their use in a provisional display frame.
use super::PreviewRenderer;
use crate::rendering::preview::{
    DisplayFrame, PhotographRequest,
    view::rendering::{ImageRequest, Request},
};
use crate::{
    Error,
    evaluation::EvaluationRun,
    frame_raster::FrameRaster,
    photographic::{
        camera::{ProcessingSource, SourceGeometry, identity::Identity},
        graph::view_source::SourceRequest,
    },
    rendering::OutputTarget,
};
use glam::DMat3;
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// Uploaded samples with no frame or display target chosen yet.
#[derive(Clone)]
pub struct GpuProxy {
    device: crate::gpu::submission::DeviceId,
    source: Arc<ProcessingSource>,
    identity: Identity,
    size: [u32; 2],
}

impl PreviewRenderer {
    pub fn developed_proxy(
        &self,
        source: &crate::scan::DevelopedSource,
        maximum_edge: u32,
    ) -> Result<GpuProxy, Error> {
        let (width, height, samples) = source.preview_source(maximum_edge)?;
        let area = source.area();
        let size = [width, height];
        self.upload_proxy(
            size,
            &samples,
            source.camera_to_ap1(),
            [area.x, area.y, area.width, area.height],
            Identity::camera(source.identity()),
        )
    }

    pub fn camera_proxy(
        &self,
        pixels: &Arc<crate::scan::CameraPixels>,
        source_area: [u32; 4],
    ) -> Result<GpuProxy, Error> {
        self.upload_proxy(
            pixels.dimensions(),
            pixels.pixels(),
            pixels.camera_to_ap1(),
            source_area,
            Identity::proxy(pixels),
        )
    }

    fn upload_proxy(
        &self,
        size: [u32; 2],
        pixels: &[[f32; 4]],
        matrix: DMat3,
        area: [u32; 4],
        identity: Identity,
    ) -> Result<GpuProxy, Error> {
        let device = self.evaluation.device();
        let geometry = SourceGeometry::new(area, size)?;
        let source = ProcessingSource::new_continuous(device, pixels, matrix, Some(geometry))?;
        Ok(GpuProxy {
            device: self.queue.device_id(),
            source: Arc::new(source),
            identity,
            size,
        })
    }
}

impl GpuProxy {
    pub fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source)
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn byte_len(&self) -> u64 {
        self.source.byte_len()
    }
}

impl PreviewRenderer {
    pub async fn request_frame(
        self: &Arc<Self>,
        proxy: &GpuProxy,
        frame: FrameRaster,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Result<Option<Arc<DisplayFrame>>, Error> {
        let request = self
            .proxy_request(proxy, &capture, SourceRequest::for_frame(frame)?, target)
            .await?;
        let Some(images) = request
            .produce(&self.queue, &EvaluationRun::default(), || false)
            .await?
        else {
            return Ok(None);
        };
        let image = images.into_iter().next().expect("one proxy frame raster");
        DisplayFrame::from_image(self.evaluation.device(), image, capture, target).map(Some)
    }

    async fn proxy_request(
        self: &Arc<Self>,
        proxy: &GpuProxy,
        capture: &PhotographRequest,
        spec: SourceRequest,
        target: OutputTarget,
    ) -> Result<Request, Error> {
        if !self.queue.owns(&proxy.device) {
            return Err(Error::InvalidParameter(
                "proxy belongs to a different GPU device",
            ));
        }
        let spec = spec.capture(proxy.identity.clone())?;
        let targets = self.preview_targets().await?;
        let definition = self
            .preview(targets.get(target))
            .proxy(capture, &proxy.source, &spec)
            .await?;
        Request::new(
            self.evaluation.clone(),
            vec![ImageRequest::new(definition, spec)?],
        )
    }
}
