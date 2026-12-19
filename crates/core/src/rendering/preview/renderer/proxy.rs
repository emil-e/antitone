//! Immutable camera samples and their use in a provisional display frame.
use super::PreviewRenderer;
use crate::rendering::preview::{
    DisplayFrame, PhotographRequest,
    view::rendering::{ImageRequest, Request},
};
use crate::{
    Error,
    frame_raster::FrameRaster,
    photographic::{
        camera::{ProcessingSource, SourceGeometry, identity::Identity},
        graph::view_source::SourceRequest,
    },
    rendering::OutputTarget,
};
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
    pub fn camera_proxy(
        &self,
        pixels: &crate::scan::CameraPixels,
        source_area: [u32; 4],
    ) -> Result<GpuProxy, Error> {
        let size = pixels.dimensions();
        let geometry = SourceGeometry::new(source_area, size)?;
        let source = ProcessingSource::new_continuous(
            self.evaluation.device(),
            &pixels.expand(),
            pixels.camera_to_ap1(),
            Some(geometry),
        )?;
        Ok(GpuProxy {
            device: self.queue.device_id(),
            source: Arc::new(source),
            identity: Identity::proxy(pixels),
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
        &self,
        proxy: &GpuProxy,
        frame: FrameRaster,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Result<Option<Arc<DisplayFrame>>, Error> {
        let request = self
            .proxy_request(proxy, &capture, SourceRequest::for_frame(frame)?, target)
            .await?;
        let Some(images) = request.produce(&self.queue, || false).await? else {
            return Ok(None);
        };
        let image = images.into_iter().next().expect("one proxy frame raster");
        DisplayFrame::from_image(self.evaluation.device(), image, capture, target).map(Some)
    }

    async fn proxy_request(
        &self,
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
        let definition = self
            .preview(target)?
            .proxy(capture, &proxy.source, &spec)
            .await?;
        Request::new(
            self.evaluation.clone(),
            vec![ImageRequest::new(definition, spec)?],
        )
    }
}
