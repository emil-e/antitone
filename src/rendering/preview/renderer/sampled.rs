use super::PreviewRenderer;
use crate::{
    Error,
    color::OutputTarget,
    image_recipe::ImageRecipe,
    photographic::graph::request::PhotographRequest,
    rendering::preview::{
        CameraCalculation,
        view::{DisplayFrame, PreparedRaster, ViewKernels},
    },
    scan::CameraPixels,
};
use std::sync::Arc;

pub(crate) enum SampledPreview<'a> {
    Proxy(&'a CameraPixels),
    Retained(&'a Arc<PreparedRaster>),
}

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
        crate::photo_preparation::resolve_sampled_reference(&recipe.neutral, proxy)?;
        self.sampled(SampledPreview::Proxy(proxy), recipe, target, cancelled)
    }

    pub fn render_retained_proxy(
        &self,
        frame: &DisplayFrame,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<DisplayFrame>, Error> {
        let raster = frame
            .product()
            .ok_or(Error::InvalidParameter("no retained camera preview"))?;
        // A new recipe for the same retained pixels need not reopen the RAW just
        // because it came from a caller without the document's shared memo.
        if !recipe.neutral.input.is_negative()
            && recipe.neutral.starting_exposure().is_none()
            && let Some(previous) = frame.capture().recipe()
            && previous.neutral.source_development == recipe.neutral.source_development
            && let Some(reference) = previous.neutral.starting_exposure()
        {
            let _ = recipe
                .neutral
                .source_development
                .reference()
                .set(reference.clone());
        }
        self.sampled(SampledPreview::Retained(raster), recipe, target, cancelled)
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
        let geometry = crate::acquisition::camera::SourceGeometry::new(area, size)?;
        pollster::block_on(CameraCalculation::new_continuous_shared(
            self.evaluation.clone(),
            self.looks.clone(),
            targets.get(target),
            size,
            &proxy.pixels,
            proxy.matrix,
            Some(geometry),
        ))
        .map(|image| {
            Arc::new(image.with_source(
                self.corrections.clone(),
                crate::acquisition::camera::identity::Identity::proxy(proxy),
            ))
        })
    }

    pub(crate) fn sampled(
        &self,
        source: SampledPreview<'_>,
        recipe: Arc<ImageRecipe>,
        target: OutputTarget,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<DisplayFrame>, Error> {
        let targets = self.targets()?;
        let transform = targets.get(target);
        let area = recipe
            .neutral
            .source_development
            .resolved()?
            .layout
            .active_area
            .into();
        let mut recipe = recipe;
        if recipe.neutral.reference.is_none()
            && let Some(reference) = recipe.neutral.starting_exposure().cloned()
        {
            Arc::make_mut(&mut recipe).neutral.reference = Some(reference);
        }
        let capture = PhotographRequest::Recipe(recipe);
        let field = capture.correction(&self.corrections)?;
        match source {
            SampledPreview::Proxy(proxy) => {
                let device = self.evaluation.device();
                let kernels = self
                    .proxy_kernels
                    .get_or_init(|| pollster::block_on(ViewKernels::new(device)))
                    .clone()?;
                let prepared = PreparedRaster::camera_preview(
                    self.evaluation.clone(),
                    &self.queue,
                    &self.looks,
                    transform,
                    kernels,
                    proxy,
                    field,
                    area,
                    &capture,
                    cancelled,
                )?;
                DisplayFrame::from_image(device, prepared, capture, transform.output_target())
            }
            SampledPreview::Retained(source) => DisplayFrame::render_from_retained(
                &self.queue,
                source.clone(),
                capture,
                field,
                &self.looks,
                transform,
                cancelled,
            ),
        }
    }
}
