use super::PreviewRenderer;
use crate::{
    Error,
    color::OutputTarget,
    image_recipe::ImageRecipe,
    photographic::{SharedAllocation, graph::request::PhotographRequest},
    rendering::preview::{
        CameraCalculation,
        view::{DisplayFrame, PreparedRaster, UploadedCameraProxy, ViewKernels},
    },
    scan::CameraPixels,
};
use std::sync::Arc;

/// A complete graded thumbnail calculation and the source retained for later edits.
pub struct ThumbnailCalculation {
    camera: Arc<UploadedCameraProxy>,
    definition: crate::evaluation::Value,
    recipe: Arc<ImageRecipe>,
    target: OutputTarget,
}

impl ThumbnailCalculation {
    /// Conservative processing cost beyond the base camera and output rasters.
    pub fn estimated_bytes(recipe: &ImageRecipe, image_bytes: u64) -> Option<u64> {
        let mut bytes = recipe.luts.estimated_gpu_bytes(image_bytes)?;
        if recipe.grain.enabled {
            bytes = bytes.checked_add(image_bytes)?;
        }
        let grade = crate::photographic::stages::grading::Grading::byte_len_for(&recipe.grade)
            + recipe.grade.retained_bytes() as u64;
        bytes.checked_add(2 * grade)
    }
}

impl PreviewRenderer {
    /// Already resident allocations included in the estimate. Never start preparation.
    pub fn reusable_allocations(
        &self,
        recipe: &ImageRecipe,
    ) -> impl Iterator<Item = SharedAllocation> + use<> {
        self.looks
            .reusable(&recipe.luts)
            .map(|lut| lut.allocation())
    }

    pub async fn camera_thumbnail(
        &self,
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
        let camera = UploadedCameraProxy::upload(self.evaluation.device(), proxy, area)?;
        self.thumbnail(camera, recipe, target).await
    }

    pub async fn retained_thumbnail(
        &self,
        frame: &DisplayFrame,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
    ) -> Result<ThumbnailCalculation, Error> {
        let camera = frame
            .product()
            .and_then(|raster| raster.thumbnail_proxy.clone())
            .ok_or(Error::InvalidParameter("no retained camera preview"))?;
        self.thumbnail(camera, recipe, target).await
    }

    /// Complete a background product without involving a desktop paint pass.
    pub fn finish_frame(
        &self,
        frame: &Arc<DisplayFrame>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        let device = self.evaluation.device();
        frame.ensure_submitted(device, &self.queue, &|| {});
        while frame.in_flight() {
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|error| Error::Gpu(error.to_string()))?;
            if cancelled() {
                return Ok(false);
            }
        }
        Ok(!cancelled())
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

    async fn thumbnail(
        &self,
        camera: Arc<UploadedCameraProxy>,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
    ) -> Result<ThumbnailCalculation, Error> {
        let device = self.evaluation.device();
        let targets = self.targets()?;
        let transform = targets.get(target);
        let definition = crate::photographic::graph::composition::preview::Preview {
            limits: &device.limits(),
            corrections: &self.corrections,
            looks: &self.looks,
            target: transform,
        }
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
    ) -> Result<Arc<DisplayFrame>, Error> {
        let ThumbnailCalculation {
            camera,
            definition,
            recipe,
            target,
        } = calculation;
        let device = self.evaluation.device();
        let kernels = self
            .proxy_kernels
            .get_or_init(|| pollster::block_on(ViewKernels::new(device)))
            .clone()?;
        let prepared = PreparedRaster::thumbnail_on_worker(
            &self.evaluation,
            kernels,
            camera,
            definition,
            &self.queue,
            cancelled,
        )?;
        DisplayFrame::from_image(device, prepared, PhotographRequest::Recipe(recipe), target)
    }
}
