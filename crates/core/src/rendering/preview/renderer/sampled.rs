use super::PreviewRenderer;
use crate::{
    Error,
    color::OutputTarget,
    image_recipe::ImageRecipe,
    photographic::graph::request::PhotographRequest,
    rendering::preview::{
        CameraCalculation,
        view::{DisplayFrame, PreparedRaster, UploadedCameraProxy, ViewKernels},
    },
    scan::CameraPixels,
};
use std::sync::Arc;

impl PreviewRenderer {
    pub fn render_camera_proxy(
        &self,
        proxy: &CameraPixels,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<DisplayFrame>, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        PhotographRequest::Recipe(recipe.clone()).require_proxy(proxy)?;
        let area = recipe
            .neutral
            .binding
            .development()
            .layout
            .active_area
            .into();
        let camera = UploadedCameraProxy::upload(self.evaluation.device(), proxy, area)?;
        self.render_thumbnail(camera, recipe, target, cancelled)
    }

    pub fn render_retained_proxy(
        &self,
        frame: &DisplayFrame,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<DisplayFrame>, Error> {
        let camera = frame
            .product()
            .and_then(|raster| raster.thumbnail_proxy.clone())
            .ok_or(Error::InvalidParameter("no retained camera preview"))?;
        self.render_thumbnail(camera, recipe, target, cancelled)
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

    fn render_thumbnail(
        &self,
        camera: Arc<UploadedCameraProxy>,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<DisplayFrame>, Error> {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let device = self.evaluation.device();
        let targets = self.targets()?;
        let transform = targets.get(target);
        let definition =
            camera.definition(device, &self.corrections, &recipe, &self.looks, transform)?;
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
