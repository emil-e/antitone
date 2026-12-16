//! Immutable camera-proxy input; presentation products own their complete endpoints.
use super::{
    DisplayFrame, PhotographRequest, ViewKernels,
    view::{PreparedRaster, rendering::Request},
};
use crate::Error;
use crate::photographic::camera::ProcessingSource;
use crate::photographic::camera::SourceGeometry;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::stages::{
    display_rendering as drt, flat_field::resources::Cache, look::Looks,
};
#[cfg(test)]
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::OutputTarget;
use crate::{evaluation, frame_raster::FrameRaster, gpu::submission::Queue};
use glam::DMat3;
use std::sync::Arc;
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct GpuProxy(Arc<ProxyState>);

struct ProxyState {
    evaluation: evaluation::Context,
    looks: Arc<Looks>,
    targets: Arc<drt::Targets>,
    source: Arc<ProcessingSource>,
    identity: Option<crate::photographic::camera::identity::Identity>,
    corrections: Arc<Cache>,
    size: [u32; 2],
}

impl GpuProxy {
    #[cfg(test)]
    pub(crate) fn new(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        targets: Arc<drt::Targets>,
        size: [u32; 2],
        pixels: &[[u16; 4]],
        matrix: DMat3,
        geometry: SourceGeometry,
    ) -> Result<Self, Error> {
        if size[0].checked_mul(size[1]).map(u64::from) != Some(pixels.len() as u64) {
            return Err(Error::InvalidParameter(
                "source dimensions do not match the GPU image",
            ));
        }
        let source = ProcessingSource::new(evaluation.device(), pixels, matrix, Some(geometry))?;
        Ok(Self::from_source(evaluation, looks, targets, size, source))
    }

    pub(crate) fn new_continuous(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        targets: Arc<drt::Targets>,
        size: [u32; 2],
        pixels: &[[f32; 4]],
        matrix: DMat3,
        geometry: SourceGeometry,
    ) -> Result<Self, Error> {
        if size[0].checked_mul(size[1]).map(u64::from) != Some(pixels.len() as u64) {
            return Err(Error::InvalidParameter(
                "source dimensions do not match the GPU image",
            ));
        }
        let source =
            ProcessingSource::new_continuous(evaluation.device(), pixels, matrix, Some(geometry))?;
        Ok(Self::from_source(evaluation, looks, targets, size, source))
    }

    fn from_source(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        targets: Arc<drt::Targets>,
        size: [u32; 2],
        source: ProcessingSource,
    ) -> Self {
        let corrections = Arc::new(Cache::new(evaluation.device()));
        Self(Arc::new(ProxyState {
            evaluation,
            looks,
            targets,
            source: Arc::new(source),
            identity: None,
            corrections,
            size,
        }))
    }

    pub(crate) fn with_source(
        mut self,
        identity: crate::photographic::camera::identity::Identity,
        corrections: Arc<Cache>,
    ) -> Result<Self, Error> {
        let state = Arc::get_mut(&mut self.0).ok_or(Error::InvalidParameter(
            "proxy identity must be captured before sharing",
        ))?;
        state.identity = Some(identity);
        state.corrections = corrections;
        Ok(self)
    }

    pub fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.source, &other.0.source)
    }

    pub fn size(&self) -> [u32; 2] {
        self.0.size
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fn view_source(
        &self,
        queue: &crate::gpu::submission::Queue,
        kernels: Arc<crate::rendering::preview::view::ViewKernels>,
        input: &AuthoredPhotograph,
        spec: crate::photographic::graph::view_source::SourceRequest,
    ) -> Result<Arc<crate::rendering::preview::view::PreparedRaster>, Error> {
        crate::rendering::preview::view::PreparedRaster::from_processing_with_display(
            self.0.evaluation.clone(),
            (self.0.looks.clone(), self.0.targets.clone()),
            queue,
            kernels,
            self.0.source.clone(),
            input,
            spec.with_identity(self.0.identity.clone().unwrap_or_else(|| {
                crate::photographic::camera::identity::Identity::Resident(Arc::downgrade(
                    &self.0.source,
                ))
            })),
        )
    }

    pub async fn request_frame(
        &self,
        kernels: Arc<ViewKernels>,
        frame: FrameRaster,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Result<ProxyFrameWork, Error> {
        let spec = SourceRequest::for_frame(frame)?;
        let request = self.preview(kernels, &capture, spec, target).await?;
        Ok(ProxyFrameWork {
            request,
            capture,
            target,
        })
    }

    pub(crate) async fn preview(
        &self,
        kernels: Arc<crate::rendering::preview::view::ViewKernels>,
        request: &crate::photographic::graph::request::PhotographRequest,
        spec: crate::photographic::graph::view_source::SourceRequest,
        target: OutputTarget,
    ) -> Result<crate::rendering::preview::view::rendering::Request, Error> {
        use crate::rendering::preview::view::rendering::ImageRequest;
        let spec = spec.capture(self.0.identity.clone().unwrap_or_else(|| {
            crate::photographic::camera::identity::Identity::Resident(Arc::downgrade(
                &self.0.source,
            ))
        }))?;
        let definition = crate::photographic::graph::composition::preview::Preview {
            limits: &self.0.evaluation.device().limits(),
            corrections: &self.0.corrections,
            looks: &self.0.looks,
            target: self.0.targets.get(target),
        }
        .proxy(request, &self.0.source, &spec)
        .await?;
        Request::new(
            self.0.evaluation.clone(),
            kernels,
            vec![ImageRequest::new(definition, spec)?],
        )
    }

    pub fn byte_len(&self) -> u64 {
        self.0.source.byte_len()
    }
}

/// One proxy frame request. Its output retains the photograph and target it was produced for.
pub struct ProxyFrameWork {
    request: Request,
    capture: PhotographRequest,
    target: OutputTarget,
}

impl ProxyFrameWork {
    fn prepared(&self, images: Vec<Arc<PreparedRaster>>) -> PreparedProxyFrame {
        let image = images.into_iter().next().expect("one proxy frame raster");
        PreparedProxyFrame {
            image,
            capture: self.capture.clone(),
            target: self.target,
        }
    }

    pub fn ready(&self) -> Option<PreparedProxyFrame> {
        self.request.ready().map(|images| self.prepared(images))
    }

    pub async fn produce(&self, queue: &Queue) -> Result<Option<PreparedProxyFrame>, Error> {
        let images = self
            .request
            .produce(queue, &evaluation::EvaluationRun::default(), || false)
            .await?;
        Ok(images.map(|images| self.prepared(images)))
    }
}

pub struct PreparedProxyFrame {
    image: Arc<PreparedRaster>,
    capture: PhotographRequest,
    target: OutputTarget,
}

impl PreparedProxyFrame {
    pub fn display(self) -> Result<Arc<DisplayFrame>, Error> {
        let device = self.image.context().device().clone();
        DisplayFrame::from_image(&device, self.image, self.capture, self.target)
    }
}
