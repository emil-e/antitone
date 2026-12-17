//! Described image requests become view products through common evaluation.
use super::*;
use crate::{
    evaluation::{Context, Evaluation, ImageDelivery, PendingImages, RecordedImage, Value},
    photographic::graph::composition::preview::Preview,
};

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod tests;

#[derive(Clone)]
pub(crate) struct ImageRequest {
    pub definition: Value,
    pub spec: SourceRequest,
}

impl ImageRequest {
    pub(crate) fn new(definition: Value, spec: SourceRequest) -> Result<Self, Error> {
        let bounds = definition.domain().finite()?;
        if [bounds.width, bounds.height] != spec.frame().output {
            return Err(Error::InvalidParameter(
                "view image differs from requested output size",
            ));
        }
        Ok(Self { definition, spec })
    }

    pub(crate) fn evaluation(&self, context: &Context) -> Result<Evaluation, Error> {
        PreparedRaster::evaluation(context, self.definition.clone())
    }

    pub(crate) fn recorded(self, image: RecordedImage) -> Result<Arc<PreparedRaster>, Error> {
        let region = self.definition.domain().finite()?;
        PreparedRaster::from_recorded(self.spec, self.definition, region, image)
    }
}

fn view_images(
    requests: Vec<ImageRequest>,
    images: Vec<RecordedImage>,
) -> Result<Vec<Arc<PreparedRaster>>, Error> {
    requests
        .into_iter()
        .zip(images)
        .map(|(request, image)| request.recorded(image))
        .collect()
}

struct PendingView {
    job: PendingImages,
    requests: Vec<ImageRequest>,
}

/// Publish the requested rasters together so a partial view always has matching coverage.
pub(crate) struct Request {
    ready: Mutex<Option<Vec<Arc<PreparedRaster>>>>,
    pending: Mutex<Option<PendingView>>,
}

impl Request {
    pub(crate) fn new(context: Context, requests: Vec<ImageRequest>) -> Result<Self, Error> {
        let evaluations = requests
            .iter()
            .map(|request| request.evaluation(&context))
            .collect::<Result<Vec<_>, _>>()?;
        let (ready, pending) = match context.request_images(evaluations)? {
            ImageDelivery::Drawable(images) => (Some(view_images(requests, images)?), None),
            ImageDelivery::Pending(job) => (None, Some(PendingView { job, requests })),
        };
        Ok(Self {
            ready: Mutex::new(ready),
            pending: Mutex::new(pending),
        })
    }

    pub(crate) async fn photograph(
        context: Context,
        developed: &Arc<crate::scan::DevelopedSource>,
        preview: Preview<'_>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        fit_output: [u32; 2],
    ) -> Result<Self, Error> {
        let mut fit = FrameRaster::full(frame.composition)?;
        fit.output = fit_output;
        // A whole-image detail already covers every subsequent viewport.
        let partial = frame.min != fit.min || frame.max != fit.max;
        let mut requests = Vec::new();
        for raster in std::iter::once(frame).chain(partial.then_some(fit)) {
            let spec = SourceRequest::for_frame(raster)?.with_identity(
                crate::photographic::camera::identity::Identity::camera(developed.identity()),
            );
            let definition = preview.working(capture, developed, &spec).await?;
            requests.push(ImageRequest::new(definition, spec)?);
        }
        Self::new(context, requests)
    }

    pub(crate) fn ready(&self) -> Option<Vec<Arc<PreparedRaster>>> {
        self.ready.lock().unwrap().clone()
    }

    pub(crate) async fn produce(
        &self,
        queue: &crate::gpu::submission::Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Vec<Arc<PreparedRaster>>>, Error> {
        let Some(PendingView { job, requests }) = self.pending.lock().unwrap().take() else {
            return Ok(self.ready());
        };
        let images = match job.finish(queue, cancelled).await {
            Ok(images) => view_images(requests, images)?,
            Err(crate::evaluation::Error::Cancelled) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        *self.ready.lock().unwrap() = Some(images.clone());
        Ok(Some(images))
    }
}
