//! Request the visible detail and its optional Fit underlay as one batch.
use super::*;
use crate::{
    evaluation::{Context, Evaluation, GpuImage, Value},
    gpu::submission::Queue,
    photographic::graph::composition::preview::Preview,
    rendering::attachment,
};

#[cfg(all(test, feature = "render"))]
mod tests;

pub(crate) fn display_evaluation(context: &Context, value: Value) -> Result<Evaluation, Error> {
    let grid = value.domain().grid;
    let request = context.request_full(value)?;
    Ok(request.with_texture(attachment::pixels(grid)))
}

pub(in crate::rendering::preview) fn native_spec(
    source: &impl crate::source_recipe::SourcePixels,
    frame: FrameRaster,
) -> Result<SourceRequest, Error> {
    Ok(SourceRequest::for_frame(frame)?.with_identity(
        crate::photographic::camera::identity::Identity::original(source),
    ))
}

pub(crate) struct Request {
    context: Context,
    capture: PhotographRequest,
    target: OutputTarget,
    views: Vec<(SourceRequest, Value)>,
}

impl Request {
    pub(crate) fn new(
        context: Context,
        capture: PhotographRequest,
        target: OutputTarget,
        views: Vec<(SourceRequest, Value)>,
    ) -> Self {
        Self {
            context,
            capture,
            target,
            views,
        }
    }

    pub(crate) async fn photograph(
        context: Context,
        raw: &impl crate::source_recipe::SourcePixels,
        preview: Preview<'_>,
        capture: &PhotographRequest,
        target: OutputTarget,
        frame: FrameRaster,
        fit_output: [u32; 2],
    ) -> Result<Self, Error> {
        let mut fit = FrameRaster::full(frame.composition)?;
        fit.output = fit_output;
        // A whole-image detail already covers every subsequent viewport.
        let partial = frame.min != fit.min || frame.max != fit.max;
        let mut views = Vec::new();
        for raster in std::iter::once(frame).chain(partial.then_some(fit)) {
            let spec = native_spec(raw, raster)?;
            let value = preview.working(capture, raw, &spec).await?;
            views.push((spec, value));
        }
        Ok(Self::new(context, capture.clone(), target, views))
    }

    fn evaluations(&self) -> Result<Vec<Evaluation>, Error> {
        self.views
            .iter()
            .map(|(spec, value)| {
                let bounds = value.domain().finite()?;
                if [bounds.width, bounds.height] != spec.frame().output {
                    return Err(Error::InvalidParameter(
                        "view image differs from requested output size",
                    ));
                }
                display_evaluation(&self.context, value.clone())
            })
            .collect()
    }

    fn frames(self, images: Vec<GpuImage>) -> Vec<Arc<DisplayFrame>> {
        self.views
            .into_iter()
            .zip(images)
            .map(|((spec, value), image)| {
                DisplayFrame::evaluated(spec, self.capture.clone(), self.target, value, image)
            })
            .collect()
    }

    pub(crate) async fn resident_images(
        self,
        queue: &Queue,
    ) -> Result<Option<Vec<Arc<DisplayFrame>>>, Error> {
        let images = self
            .context
            .request_resident_images(queue, self.evaluations()?)
            .await?;
        Ok(images.map(|images| self.frames(images)))
    }

    pub(crate) async fn images(self, queue: &Queue) -> Result<Vec<Arc<DisplayFrame>>, Error> {
        let images = self
            .context
            .request_images(queue, self.evaluations()?)
            .await?;
        Ok(self.frames(images))
    }
}
