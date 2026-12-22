//! Immutable camera samples and their use in a provisional display frame.
use super::PreviewRenderer;
use crate::rendering::preview::{
    DisplayFrame, GpuSourceProxy, PhotographRequest,
    view::rendering::{ImageRequest, Request},
};
use crate::{
    Error, frame_raster::FrameRaster, photographic::graph::view_source::SourceRequest,
    rendering::OutputTarget,
};
use std::sync::Arc;

#[cfg(test)]
mod tests;

impl PreviewRenderer {
    pub async fn request_frame(
        &self,
        proxy: &GpuSourceProxy,
        frame: FrameRaster,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Result<Arc<DisplayFrame>, Error> {
        let request = self
            .proxy_request(proxy, &capture, SourceRequest::for_frame(frame)?, target)
            .await?;
        let images = request.images(&self.queue).await?;
        let image = images.into_iter().next().expect("one proxy frame raster");
        DisplayFrame::from_image(self.evaluation.device(), image, capture, target)
    }

    async fn proxy_request(
        &self,
        proxy: &GpuSourceProxy,
        capture: &PhotographRequest,
        spec: SourceRequest,
        target: OutputTarget,
    ) -> Result<Request, Error> {
        proxy.require_device(&self.queue)?;
        let spec = spec.capture(proxy.identity.clone())?;
        let definition = self
            .preview(target)?
            .proxy(capture, &proxy.source, &spec)
            .await?;
        Ok(Request::new(
            self.evaluation.clone(),
            vec![ImageRequest::new(definition, spec)?],
        ))
    }
}
