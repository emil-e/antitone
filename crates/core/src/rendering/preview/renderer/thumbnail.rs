//! Resident camera images and graded thumbnail calculations.
use super::PreviewRenderer;
use crate::{
    Error,
    color::OutputTarget,
    frame_raster::FrameRaster,
    geometry::Composition,
    image_recipe::ImageRecipe,
    photographic::{
        camera::{ProcessingSource, SourceGeometry},
        graph::{request::PhotographRequest, view_source::SourceRequest},
    },
    rendering::preview::{
        CameraCalculation, DisplayTexture,
        view::{DisplayFrame, PreparedRaster},
    },
    scan::CameraPixels,
};
use std::sync::Arc;

/// A complete graded thumbnail calculation and the source retained for later edits.
pub struct ThumbnailCalculation {
    camera: Arc<ThumbnailSource>,
    definition: crate::evaluation::Value,
    recipe: Arc<ImageRecipe>,
    target: OutputTarget,
}

/// Retain the camera samples and their fixed grid so a later grade can reuse both.
pub struct ThumbnailSource {
    device: crate::gpu::submission::DeviceId,
    pub(crate) spec: SourceRequest,
    pub(crate) source: ProcessingSource,
}

impl ThumbnailSource {
    fn require_device(&self, queue: &crate::gpu::submission::Queue) -> Result<(), Error> {
        if queue.owns(&self.device) {
            Ok(())
        } else {
            Err(Error::InvalidParameter(
                "thumbnail belongs to a different GPU device",
            ))
        }
    }

    pub(crate) fn upload(
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        proxy: &crate::scan::CameraPixels,
        area: crate::geometry::SourceRegion,
    ) -> Result<Arc<Self>, Error> {
        let size = proxy.dimensions();
        if size
            .into_iter()
            .any(|edge| edge > crate::scan::CameraPixels::MAX_EDGE)
            || proxy.pixels().len() as u64 != u64::from(size[0]) * u64::from(size[1])
        {
            return Err(Error::Gpu(
                "camera proxy does not match thumbnail source raster".into(),
            ));
        }
        let composition = Composition::new(area, Default::default(), Default::default())?;
        let frame = FrameRaster {
            output: size,
            ..FrameRaster::full(composition)?
        };
        let spec = SourceRequest::for_frame(frame)?.capture(
            crate::photographic::camera::identity::Identity::proxy(proxy),
        )?;
        let geometry = SourceGeometry::new([area.x, area.y, area.width, area.height], size)?;
        let source = ProcessingSource::new_continuous(
            device,
            proxy.pixels(),
            proxy.camera_to_ap1(),
            Some(geometry),
        )?;
        Ok(Arc::new(Self {
            device: queue.device_id(),
            spec,
            source,
        }))
    }
}

/// Completed presentation pixels and the camera input for the next edit.
/// The calculation and its submission are finished before this escapes the worker.
pub struct FinishedThumbnail {
    pub camera: Arc<ThumbnailSource>,
    pub texture: Arc<DisplayTexture>,
}

impl PreviewRenderer {
    pub async fn camera_thumbnail(
        self: &Arc<Self>,
        proxy: &CameraPixels,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
    ) -> Result<ThumbnailCalculation, Error> {
        PhotographRequest::Recipe(recipe.clone()).require_proxy(proxy)?;
        let area = recipe
            .neutral
            .binding
            .development()
            .layout
            .active_area
            .into();
        let camera = ThumbnailSource::upload(self.evaluation.device(), &self.queue, proxy, area)?;
        self.retained_thumbnail(camera, recipe, target).await
    }

    pub fn resident_proxy(
        &self,
        proxy: &CameraPixels,
        area: [u32; 4],
        target: OutputTarget,
    ) -> Result<Arc<CameraCalculation>, Error> {
        let targets = self.targets()?;
        let size = proxy.dimensions();
        let geometry = crate::photographic::camera::SourceGeometry::new(area, size)?;
        pollster::block_on(CameraCalculation::new_continuous_shared(
            self.evaluation.clone(),
            self.looks.clone(),
            targets.get(target),
            size,
            proxy.pixels(),
            proxy.camera_to_ap1(),
            Some(geometry),
        ))
        .map(|image| {
            Arc::new(image.with_source(
                self.corrections.clone(),
                crate::photographic::camera::identity::Identity::proxy(proxy),
            ))
        })
    }

    pub async fn retained_thumbnail(
        self: &Arc<Self>,
        camera: Arc<ThumbnailSource>,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
    ) -> Result<ThumbnailCalculation, Error> {
        camera.require_device(&self.queue)?;
        let targets = self.preview_targets().await?;
        let definition = self
            .preview(targets.get(target))
            .thumbnail(&recipe, &camera.source, &camera.spec)
            .await?;
        Ok(ThumbnailCalculation {
            camera,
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
        let prepared =
            PreparedRaster::from_recorded(camera.spec.clone(), definition, region, image)?;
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
