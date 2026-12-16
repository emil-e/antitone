//! Described image requests become view products through common evaluation.
use super::*;
use crate::{
    evaluation::{Context, Evaluation, ImageDelivery, PendingImages, RecordedImage, Value},
    image_recipe::quality::PreviewQuality,
};

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod tests;

use crate::photographic::graph::composition::preview::Preview;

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

    pub(crate) fn recorded(
        self,
        kernels: Arc<ViewKernels>,
        image: crate::evaluation::RecordedImage,
    ) -> Result<Arc<PreparedRaster>, Error> {
        let region = self.definition.domain().finite()?;
        PreparedRaster::from_recorded(kernels, self.spec, self.definition, region, image)
    }
}

fn view_images(
    kernels: &Arc<ViewKernels>,
    requests: Vec<ImageRequest>,
    images: Vec<RecordedImage>,
) -> Result<Vec<Arc<PreparedRaster>>, Error> {
    requests
        .into_iter()
        .zip(images)
        .map(|(request, image)| request.recorded(kernels.clone(), image))
        .collect()
}

struct PendingView {
    job: PendingImages,
    requests: Vec<ImageRequest>,
    kernels: Arc<ViewKernels>,
}

/// One actual view request may expose a current-image provisional raster while production runs.
pub(crate) struct Request {
    ready: Mutex<Option<Vec<Arc<PreparedRaster>>>>,
    pending: Mutex<Option<PendingView>>,
    underlay: Option<Box<Request>>,
}

impl Request {
    pub(crate) fn new(
        context: Context,
        kernels: Arc<ViewKernels>,
        requests: Vec<ImageRequest>,
    ) -> Result<Self, Error> {
        let evaluations = requests
            .iter()
            .map(|request| request.evaluation(&context))
            .collect::<Result<Vec<_>, _>>()?;
        let (ready, pending) = match context.request_images(evaluations)? {
            ImageDelivery::Drawable(images) => {
                (Some(view_images(&kernels, requests, images)?), None)
            }
            ImageDelivery::Pending(job) => (
                None,
                Some(PendingView {
                    job,
                    requests,
                    kernels,
                }),
            ),
        };
        Ok(Self {
            ready: Mutex::new(ready),
            pending: Mutex::new(pending),
            underlay: None,
        })
    }

    pub(crate) async fn photograph(
        context: Context,
        kernels: Arc<ViewKernels>,
        developed: &Arc<crate::scan::DevelopedSource>,
        preview: Preview<'_>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        previous: Option<&SourceRequest>,
    ) -> Result<Self, Error> {
        let spec = SourceRequest::for_frame(frame)?;
        let spec = spec.with_identity(crate::photographic::camera::identity::Identity::camera(
            developed.identity(),
        ));
        let request_view = async |spec: SourceRequest, quality: PreviewQuality| {
            let definition = preview.working(capture, developed, &spec, quality).await?;
            Self::new(
                context.clone(),
                kernels.clone(),
                vec![ImageRequest::new(definition, spec)?],
            )
        };
        let mut request = request_view(spec.clone(), PreviewQuality::Detail).await?;
        if request.pending.get_mut().unwrap().is_some()
            && let Some(previous) = previous.filter(|previous| {
                previous.same_source(&spec)
                    && previous.frame().composition == spec.frame().composition
                    && previous.frame() != spec.frame()
            })
        {
            // A provisional view is useful only if it can draw without waiting.
            let provisional = request_view(previous.clone(), PreviewQuality::Detail).await?;
            request.ready = provisional.ready;
        }
        let underlay = async {
            let underlay = SourceRequest::for_frame(underlay_frame(spec.frame())?)?;
            request_view(
                underlay.with_identity(spec.identity.clone()),
                PreviewQuality::Navigation,
            )
            .await
        };
        match underlay.await {
            Ok(underlay) => request.underlay = Some(Box::new(underlay)),
            Err(error) => {
                log::warn!(error = error.to_string().as_str(); "working_underlay_unavailable")
            }
        }
        Ok(request)
    }

    pub(crate) fn ready(&self) -> Option<Vec<Arc<PreparedRaster>>> {
        let mut images = self.ready.lock().unwrap().clone()?;
        if let Some(underlay) = self.underlay.as_ref().and_then(|underlay| underlay.ready()) {
            images.extend(underlay);
        }
        Some(images)
    }

    pub(crate) fn underlay_pending(&self) -> bool {
        self.underlay
            .as_ref()
            .is_some_and(|underlay| underlay.pending.lock().unwrap().is_some())
    }

    pub(crate) async fn produce_underlay(
        &self,
        queue: &crate::gpu::submission::Queue,
        run: &crate::evaluation::EvaluationRun,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), Error> {
        if let Some(underlay) = &self.underlay {
            underlay.produce(queue, run, cancelled).await?;
        }
        Ok(())
    }

    pub(crate) async fn produce(
        &self,
        queue: &crate::gpu::submission::Queue,
        run: &crate::evaluation::EvaluationRun,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Vec<Arc<PreparedRaster>>>, Error> {
        let pending = self.pending.lock().unwrap().take();
        let Some(PendingView {
            job,
            requests,
            kernels,
        }) = pending
        else {
            return Ok(self.ready());
        };
        let images = match job.finish(queue, run, cancelled).await {
            Ok(images) => view_images(&kernels, requests, images)?,
            Err(crate::evaluation::Error::Cancelled) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        *self.ready.lock().unwrap() = Some(images);
        Ok(self.ready())
    }
}
