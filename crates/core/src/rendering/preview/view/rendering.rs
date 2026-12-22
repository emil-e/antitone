//! Described image requests become view products through common evaluation.
use super::*;
use crate::{
    evaluation::{Context, Evaluation, RecordedImage, Value},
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

pub(crate) struct Request {
    context: Context,
    requests: Vec<ImageRequest>,
}

impl Request {
    pub(crate) fn new(context: Context, requests: Vec<ImageRequest>) -> Self {
        Self { context, requests }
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
        Ok(Self::new(context, requests))
    }

    fn evaluations(&self) -> Result<Vec<Evaluation>, Error> {
        self.requests
            .iter()
            .map(|request| request.evaluation(&self.context))
            .collect()
    }

    pub(crate) async fn resident_images(self) -> Result<Option<Vec<Arc<PreparedRaster>>>, Error> {
        self.context
            .request_resident_images(self.evaluations()?)
            .await?
            .map(|images| view_images(self.requests, images))
            .transpose()
    }

    pub(crate) async fn images(
        self,
        queue: &crate::gpu::submission::Queue,
    ) -> Result<Vec<Arc<PreparedRaster>>, Error> {
        let images = self
            .context
            .request_images(queue, self.evaluations()?)
            .await?;
        view_images(self.requests, images)
    }
}
