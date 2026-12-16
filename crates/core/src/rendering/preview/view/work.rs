use super::{DisplayFrame, PhotographRequest, PreparedRaster, ViewKernels, rendering};
use crate::{
    Error, evaluation::EvaluationRun, frame_raster::FrameRaster, gpu::submission::Queue,
    photographic::stages::display_rendering as drt, scan::DevelopedSource,
};
use std::sync::Arc;

#[cfg(all(test, feature = "render"))]
mod tests;

/// One captured detail calculation and its optional coarse coverage.
pub struct ViewWork {
    request: rendering::Request,
    capture: PhotographRequest,
    target: crate::rendering::OutputTarget,
}

#[derive(Clone)]
pub struct PreparedView {
    raster: Arc<PreparedRaster>,
    capture: PhotographRequest,
    target: crate::rendering::OutputTarget,
}

pub struct ViewImages {
    pub detail: PreparedView,
    pub underlay: Option<PreparedView>,
}

impl ViewWork {
    pub fn new(
        renderer: &crate::rendering::preview::PreviewRenderer,
        kernels: Arc<ViewKernels>,
        source: &Arc<DevelopedSource>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        transform: &drt::Target,
        previous: Option<&PreparedView>,
    ) -> impl Future<Output = Result<Self, Error>> + use<> {
        // A pending graph can outlive the paint and the previous raster it refreshes.
        let context = renderer.evaluation.clone();
        let corrections = renderer.corrections.clone();
        let looks = renderer.looks.clone();
        let source = source.clone();
        let capture = capture.clone();
        let transform = transform.clone();
        let previous = previous.map(|view| view.raster.spec.clone());
        async move {
            let limits = context.device().limits();
            let request = rendering::Request::photograph(
                context,
                kernels,
                &source,
                crate::photographic::graph::composition::preview::Preview {
                    limits: &limits,
                    corrections: &corrections,
                    looks: &looks,
                    target: &transform,
                },
                &capture,
                frame,
                previous.as_ref(),
            )
            .await?;
            Ok(Self {
                request,
                capture,
                target: transform.output_target(),
            })
        }
    }

    fn images(&self, images: Vec<Arc<PreparedRaster>>) -> ViewImages {
        let mut images = images.into_iter().map(|raster| PreparedView {
            raster,
            capture: self.capture.clone(),
            target: self.target,
        });
        ViewImages {
            detail: images.next().expect("detail image product"),
            underlay: images.next(),
        }
    }

    pub fn ready(&self) -> Option<ViewImages> {
        self.request.ready().map(|images| self.images(images))
    }

    pub fn underlay_pending(&self) -> bool {
        self.request.underlay_pending()
    }

    pub fn fill(&self) -> ViewProduction<'_> {
        ViewProduction {
            work: self,
            run: EvaluationRun::default(),
        }
    }
}

/// One acquisition can share a source lease between detail and coarse coverage.
/// Dropping it releases that lease whether or not optional retention admitted it.
pub struct ViewProduction<'a> {
    work: &'a ViewWork,
    run: EvaluationRun,
}

impl ViewProduction<'_> {
    pub async fn produce(
        &self,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<ViewImages>, Error> {
        self.work
            .request
            .produce(queue, &self.run, cancelled)
            .await
            .map(|images| images.map(|images| self.work.images(images)))
    }

    pub async fn produce_underlay(
        &self,
        queue: &Queue,
        cancelled: impl Fn() -> bool,
    ) -> Result<(), Error> {
        self.work
            .request
            .produce_underlay(queue, &self.run, cancelled)
            .await
    }
}

impl PreparedView {
    pub fn frame(&self) -> FrameRaster {
        self.raster.spec.frame()
    }

    pub fn matches_display(&self, frame: &DisplayFrame) -> bool {
        frame.matches_capture(&self.raster.spec, &self.capture, self.target)
            && frame.uses_image(&self.raster)
    }

    pub fn display(&self) -> Result<Arc<DisplayFrame>, Error> {
        DisplayFrame::from_image(
            self.raster.context().device(),
            self.raster.clone(),
            self.capture.clone(),
            self.target,
        )
    }

    pub fn same_product(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.raster, &other.raster)
    }

    pub fn refresh(
        &self,
        renderer: &crate::rendering::preview::PreviewRenderer,
        source: &Arc<DevelopedSource>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        target: &drt::Target,
    ) -> impl Future<Output = Result<ViewWork, Error>> + use<> {
        ViewWork::new(
            renderer,
            self.raster.kernels().clone(),
            source,
            capture,
            frame,
            target,
            Some(self),
        )
    }

    pub fn evict_optional(&self) {
        self.raster.context().evict_optional();
    }
}
