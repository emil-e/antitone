//! Immutable camera samples and their use in a provisional display frame.
use super::{PreviewEndpoint, PreviewRenderer};
use crate::rendering::preview::{
    DisplayFrame, GpuCaptureProxy, PhotographRequest, view::rendering::Request,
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
        proxy: &GpuCaptureProxy,
        frame: FrameRaster,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Result<Arc<DisplayFrame>, Error> {
        let request = self
            .proxy_request(proxy, &capture, SourceRequest::for_frame(frame)?, target)
            .await?;
        let mut frames = request.images(&self.queue).await?;
        Ok(frames.pop().expect("one proxy frame"))
    }

    /// One working grid reconstructed from reduced camera samples.
    pub async fn proxy_image(
        &self,
        proxy: &GpuCaptureProxy,
        capture: &PhotographRequest,
        frame: FrameRaster,
        endpoint: PreviewEndpoint,
    ) -> Result<crate::evaluation::Value, Error> {
        let (_, image) = self
            .proxy_definition(proxy, capture, SourceRequest::for_frame(frame)?, endpoint)
            .await?;
        Ok(image)
    }

    async fn proxy_definition(
        &self,
        proxy: &GpuCaptureProxy,
        capture: &PhotographRequest,
        spec: SourceRequest,
        endpoint: PreviewEndpoint,
    ) -> Result<(SourceRequest, crate::evaluation::Value), Error> {
        proxy.require_device(&self.queue)?;
        let spec = spec.capture(proxy.identity.clone())?;
        let image = self
            .preview(endpoint)?
            .proxy(capture, &proxy.source, &spec)
            .await?;
        Ok((spec, image))
    }

    async fn proxy_request(
        &self,
        proxy: &GpuCaptureProxy,
        capture: &PhotographRequest,
        spec: SourceRequest,
        target: OutputTarget,
    ) -> Result<Request, Error> {
        let view = self
            .proxy_definition(proxy, capture, spec, PreviewEndpoint::Display(target))
            .await?;
        Ok(Request::new(
            self.evaluation.clone(),
            capture.clone(),
            target,
            vec![view],
        ))
    }
}
