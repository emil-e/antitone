//! Detail and navigation work for a native photograph.
use super::PreviewRenderer;
use crate::rendering::preview::{
    DisplayFrame, PhotographRequest,
    view::{PreparedRaster, rendering},
};
use crate::{
    Error, evaluation::EvaluationRun, frame_raster::FrameRaster, gpu::submission::Queue,
    rendering::OutputTarget, scan::DevelopedSource,
};
use std::sync::Arc;

#[cfg(all(test, feature = "render"))]
mod tests;

/// One captured detail calculation and its optional coarse coverage.
pub struct ViewWork {
    request: rendering::Request,
    queue: Queue,
    capture: PhotographRequest,
    target: OutputTarget,
}

#[derive(Clone)]
pub struct PreparedView {
    raster: Arc<PreparedRaster>,
    capture: PhotographRequest,
    target: OutputTarget,
}

pub struct ViewImages {
    pub detail: PreparedView,
    pub underlay: Option<PreparedView>,
}

impl PreviewRenderer {
    pub fn working_view(
        self: &Arc<Self>,
        source: &Arc<DevelopedSource>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        target: OutputTarget,
        previous: Option<&PreparedView>,
    ) -> impl Future<Output = Result<ViewWork, Error>> + use<> {
        // A pending graph can outlive the paint and the previous raster it refreshes.
        let renderer = self.clone();
        let source = source.clone();
        let capture = capture.clone();
        let previous = previous.map(|view| view.raster.spec.clone());
        async move {
            let targets = renderer.preview_targets().await?;
            let request = rendering::Request::photograph(
                renderer.evaluation.clone(),
                &source,
                renderer.preview(targets.get(target)),
                &capture,
                frame,
                previous.as_ref(),
            )
            .await?;
            Ok(ViewWork {
                request,
                queue: renderer.queue.clone(),
                capture,
                target,
            })
        }
    }
}

impl ViewWork {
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
    pub async fn produce(&self, cancelled: impl Fn() -> bool) -> Result<Option<ViewImages>, Error> {
        self.work
            .request
            .produce(&self.work.queue, &self.run, cancelled)
            .await
            .map(|images| images.map(|images| self.work.images(images)))
    }

    pub async fn produce_underlay(&self, cancelled: impl Fn() -> bool) -> Result<(), Error> {
        self.work
            .request
            .produce_underlay(&self.work.queue, &self.run, cancelled)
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

    pub fn evict_optional(&self) {
        self.raster.context().evict_optional();
    }
}
