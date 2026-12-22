//! Detail and navigation work for a native photograph.
use super::PreviewRenderer;
use crate::rendering::preview::{
    DisplayFrame, PhotographRequest,
    view::{PreparedRaster, rendering},
};
use crate::{Error, frame_raster::FrameRaster, rendering::OutputTarget, scan::DevelopedSource};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::sync::Arc;

#[cfg(all(test, feature = "render"))]
mod tests;

/// A viewport and, when only part of the photograph is visible, its matching Fit image.
pub type ViewWork = Shared<BoxFuture<'static, Result<ViewImages, Error>>>;

#[derive(Clone)]
pub struct PreparedView {
    raster: Arc<PreparedRaster>,
    capture: PhotographRequest,
    target: OutputTarget,
}

#[derive(Clone)]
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
        fit_output: [u32; 2],
    ) -> impl Future<Output = Result<ViewWork, Error>> + use<> {
        let renderer = self.clone();
        let source = source.clone();
        let capture = capture.clone();
        async move {
            let request = rendering::Request::photograph(
                renderer.evaluation.clone(),
                &source,
                renderer.preview(target)?,
                &capture,
                frame,
                fit_output,
            )
            .await?;
            Ok(async move {
                let images = request.images(&renderer.queue).await?;
                Ok(ViewImages::new(images, &capture, target))
            }
            .boxed()
            .shared())
        }
    }

    /// A superseded viewport is useful only if it can be regraded without
    /// acquiring or producing inputs for a second grid.
    pub async fn regrade_view(
        &self,
        source: &Arc<DevelopedSource>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        target: OutputTarget,
        fit_output: [u32; 2],
    ) -> Result<Option<ViewImages>, Error> {
        let request = rendering::Request::photograph(
            self.evaluation.clone(),
            source,
            self.preview(target)?,
            capture,
            frame,
            fit_output,
        )
        .await?;
        Ok(request
            .resident_images()
            .await?
            .map(|images| ViewImages::new(images, capture, target)))
    }
}

impl ViewImages {
    fn new(
        images: Vec<Arc<PreparedRaster>>,
        capture: &PhotographRequest,
        target: OutputTarget,
    ) -> Self {
        let mut images = images.into_iter().map(|raster| PreparedView {
            raster,
            capture: capture.clone(),
            target,
        });
        Self {
            detail: images.next().expect("detail image product"),
            underlay: images.next(),
        }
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
