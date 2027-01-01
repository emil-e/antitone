//! Resident camera images and graded thumbnail calculations.
use super::PreviewRenderer;
use crate::{
    Error,
    color::OutputTarget,
    frame_raster::FrameRaster,
    geometry::Composition,
    image_recipe::ImageRecipe,
    photographic::graph::view_source::SourceRequest,
    rendering::preview::{
        CameraCalculation, DisplayTexture, GpuCaptureProxy, view::rendering::display_evaluation,
    },
};
use std::sync::Arc;

/// A complete graded thumbnail calculation and the source retained for later edits.
pub struct ThumbnailCalculation {
    camera: Arc<GpuCaptureProxy>,
    evaluation: crate::evaluation::Evaluation,
    target: OutputTarget,
}

/// Completed presentation pixels and the camera input for the next edit.
/// The calculation and its submission are finished before this escapes the worker.
pub struct FinishedThumbnail {
    pub camera: Arc<GpuCaptureProxy>,
    pub texture: Arc<DisplayTexture>,
}

impl GpuCaptureProxy {
    pub(crate) fn thumbnail_request(&self) -> Result<SourceRequest, Error> {
        let area = self.raster().region();
        let composition = Composition::new(area, Default::default(), Default::default())?;
        let frame = FrameRaster {
            output: self.size(),
            ..FrameRaster::full(composition)?
        };
        SourceRequest::for_frame(frame)?.capture(self.identity.clone())
    }
}

impl PreviewRenderer {
    pub fn resident_proxy(
        &self,
        proxy: Arc<GpuCaptureProxy>,
        target: OutputTarget,
    ) -> Result<Arc<CameraCalculation>, Error> {
        proxy.require_device(&self.queue)?;
        Ok(Arc::new(CameraCalculation::from_proxy(
            self.evaluation.clone(),
            self.looks.clone(),
            self.targets()?.get(target),
            self.corrections.clone(),
            proxy,
        )))
    }

    pub async fn thumbnail(
        &self,
        camera: Arc<GpuCaptureProxy>,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
    ) -> Result<ThumbnailCalculation, Error> {
        camera.require_device(&self.queue)?;
        let spec = camera.thumbnail_request()?;
        let definition = self
            .preview(super::PreviewEndpoint::Display(target))?
            .thumbnail(&recipe, &camera.source, &spec)
            .await?;
        Ok(ThumbnailCalculation {
            camera,
            evaluation: display_evaluation(&self.evaluation, definition)?.without_retention(),
            target,
        })
    }

    pub fn render_thumbnail(
        &self,
        calculation: ThumbnailCalculation,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<FinishedThumbnail>, Error> {
        let ThumbnailCalculation {
            camera,
            evaluation,
            target,
        } = calculation;
        camera.require_device(&self.queue)?;
        let image = self
            .evaluation
            .request_image_on_worker(evaluation, &self.queue, cancelled)?;
        Ok(self
            .finish_submission(image.completion(), cancelled)?
            .then(|| FinishedThumbnail {
                camera,
                texture: DisplayTexture::from_delivery(&image, target),
            }))
    }
}
