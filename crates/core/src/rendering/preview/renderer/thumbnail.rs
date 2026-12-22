//! Resident camera images and graded thumbnail calculations.
use super::PreviewRenderer;
use crate::{
    Error,
    color::OutputTarget,
    frame_raster::FrameRaster,
    geometry::Composition,
    image_recipe::ImageRecipe,
    photographic::graph::request::PhotographRequest,
    photographic::graph::view_source::SourceRequest,
    rendering::preview::{
        CameraCalculation, DisplayTexture, GpuSourceProxy,
        view::{DisplayFrame, PreparedRaster},
    },
};
use std::sync::Arc;

/// A complete graded thumbnail calculation and the source retained for later edits.
pub struct ThumbnailCalculation {
    camera: Arc<GpuSourceProxy>,
    spec: SourceRequest,
    definition: crate::evaluation::Value,
    recipe: Arc<ImageRecipe>,
    target: OutputTarget,
}

/// Completed presentation pixels and the camera input for the next edit.
/// The calculation and its submission are finished before this escapes the worker.
pub struct FinishedThumbnail {
    pub camera: Arc<GpuSourceProxy>,
    pub texture: Arc<DisplayTexture>,
}

impl GpuSourceProxy {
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
        proxy: Arc<GpuSourceProxy>,
        target: OutputTarget,
    ) -> Result<Arc<CameraCalculation>, Error> {
        proxy.require_device(&self.queue)?;
        pollster::block_on(CameraCalculation::from_proxy(
            self.evaluation.clone(),
            self.looks.clone(),
            self.targets()?.get(target),
            self.corrections.clone(),
            proxy,
        ))
        .map(Arc::new)
    }

    pub async fn thumbnail(
        &self,
        camera: Arc<GpuSourceProxy>,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
    ) -> Result<ThumbnailCalculation, Error> {
        camera.require_device(&self.queue)?;
        let spec = camera.thumbnail_request()?;
        let definition = self
            .preview(target)?
            .thumbnail(&recipe, &camera.source, &spec)
            .await?;
        Ok(ThumbnailCalculation {
            camera,
            spec,
            definition,
            recipe,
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
            spec,
            definition,
            recipe,
            target,
        } = calculation;
        camera.require_device(&self.queue)?;
        let device = self.evaluation.device();
        let region = definition.domain().finite()?;
        let image = self.evaluation.request_image_on_worker(
            PreparedRaster::evaluation(&self.evaluation, definition.clone())?,
            &self.queue,
            cancelled,
        )?;
        let prepared = PreparedRaster::from_recorded(spec, definition, region, image)?;
        let frame =
            DisplayFrame::from_image(device, prepared, PhotographRequest::Recipe(recipe), target)?;
        Ok(self
            .finish_frame(&frame, cancelled)?
            .then(|| FinishedThumbnail {
                camera,
                texture: frame.texture().clone(),
            }))
    }
}
