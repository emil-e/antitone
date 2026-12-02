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

pub(crate) struct Intent<'a> {
    pub capture: &'a PhotographRequest,
    pub frame: FrameRaster,
    pub looks: &'a crate::photographic::stages::look::Looks,
    pub transform: &'a crate::photographic::stages::display_rendering::Target,
}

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
        context: Context,
        kernels: Arc<ViewKernels>,
        image: crate::evaluation::RecordedImage,
    ) -> Result<Arc<PreparedRaster>, Error> {
        let region = self.definition.domain().finite()?;
        PreparedRaster::from_recorded(context, kernels, self.spec, self.definition, region, image)
    }
}

fn view_images(
    context: &Context,
    kernels: &Arc<ViewKernels>,
    requests: Vec<ImageRequest>,
    images: Vec<RecordedImage>,
) -> Result<Vec<Arc<PreparedRaster>>, Error> {
    requests
        .into_iter()
        .zip(images)
        .map(|(request, image)| request.recorded(context.clone(), kernels.clone(), image))
        .collect()
}

struct PendingView {
    job: PendingImages,
    requests: Vec<ImageRequest>,
    context: Context,
    kernels: Arc<ViewKernels>,
}

/// One actual view request may expose a current-image provisional raster while production runs.
pub(crate) struct Request {
    ready: Mutex<Option<Vec<Arc<PreparedRaster>>>>,
    pending: Mutex<Option<PendingView>>,
    underlay: Option<Box<Request>>,
}

impl Request {
    fn new(
        context: Context,
        kernels: Arc<ViewKernels>,
        requests: Vec<ImageRequest>,
    ) -> Result<Self, Error> {
        let evaluations = requests
            .iter()
            .map(|request| request.evaluation(&context))
            .collect::<Result<Vec<_>, _>>()?;
        let (ready, pending) = match context.request_images(evaluations)? {
            ImageDelivery::Drawable(images) => (
                Some(view_images(&context, &kernels, requests, images)?),
                None,
            ),
            ImageDelivery::Pending(job) => (
                None,
                Some(PendingView {
                    job,
                    requests,
                    context,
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

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn camera_proxy(
        context: Context,
        looks: &crate::photographic::stages::look::Looks,
        transform: &crate::photographic::stages::display_rendering::Target,
        kernels: Arc<ViewKernels>,
        source: &Arc<ProcessingSource>,
        field: Option<Arc<GpuFlatField>>,
        capture: &PhotographRequest,
        spec: SourceRequest,
    ) -> Result<Self, Error> {
        let spec = PreparedRaster::proxy_request(source, capture, spec)?;
        let (definition, spec) = capture.sampled_output(
            &context.device().limits(),
            source,
            field,
            spec,
            looks,
            transform,
        )?;
        Self::new(context, kernels, vec![ImageRequest::new(definition, spec)?])
    }

    pub(crate) fn photograph(
        context: Context,
        kernels: Arc<ViewKernels>,
        developed: &Arc<crate::scan::DevelopedSource>,
        reference_ev: Option<f64>,
        field: Option<Arc<GpuFlatField>>,
        intent: Intent<'_>,
        previous: Option<&SourceRequest>,
    ) -> Result<Self, Error> {
        let Intent {
            capture,
            frame,
            looks,
            transform,
        } = intent;
        capture.require_native(developed, reference_ev)?;

        #[cfg(test)]
        let spec = if matches!(capture, PhotographRequest::Fixture(_)) {
            capture.source_request(frame)?
        } else {
            SourceRequest::for_frame(frame)?
        };
        #[cfg(not(test))]
        let spec = SourceRequest::for_frame(frame)?;
        let spec = spec.with_identity(crate::acquisition::camera::identity::Identity::camera(
            developed.identity(),
        ));
        let limits = context.device().limits();
        let request_view = |spec: SourceRequest, quality: PreviewQuality| {
            let image = photograph(
                &limits,
                developed,
                field.clone(),
                capture,
                (spec, quality),
                looks,
                transform,
            )?;
            Self::new(context.clone(), kernels.clone(), vec![image])
        };
        let mut request = request_view(spec.clone(), PreviewQuality::Detail)?;
        if request.pending.get_mut().unwrap().is_some()
            && let Some(previous) = previous.filter(|previous| {
                previous.same_source(&spec)
                    && previous.frame().composition == spec.frame().composition
                    && previous.frame() != spec.frame()
            })
        {
            // A provisional view is useful only if it can draw without waiting.
            let provisional = request_view(previous.clone(), PreviewQuality::Detail)?;
            request.ready = provisional.ready;
        }
        let underlay = underlay_frame(spec.frame())
            .and_then(SourceRequest::for_frame)
            .and_then(|underlay| {
                request_view(
                    underlay.with_identity(spec.identity.clone()),
                    PreviewQuality::Navigation,
                )
            });
        match underlay {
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
            context,
            kernels,
        }) = pending
        else {
            return Ok(self.ready());
        };
        let images = match job.finish(queue, run, cancelled).await {
            Ok(images) => view_images(&context, &kernels, requests, images)?,
            Err(Error::Cancelled) => return Ok(None),
            Err(error) => return Err(error),
        };
        *self.ready.lock().unwrap() = Some(images);
        Ok(self.ready())
    }
}

pub(crate) fn photograph(
    limits: &wgpu::Limits,
    developed: &Arc<crate::scan::DevelopedSource>,
    field: Option<Arc<GpuFlatField>>,
    capture: &PhotographRequest,
    request: (SourceRequest, PreviewQuality),
    looks: &crate::photographic::stages::look::Looks,
    transform: &crate::photographic::stages::display_rendering::Target,
) -> Result<ImageRequest, Error> {
    let (definition, spec) =
        capture.preview_output(limits, developed, field, request, looks, transform)?;
    ImageRequest::new(definition, spec)
}
