//! Detail and navigation work for a native photograph.
use super::{PreviewEndpoint, PreviewRenderer};
use crate::rendering::preview::{DisplayFrame, PhotographRequest, view::rendering};
use crate::{
    Error, frame_raster::FrameRaster, rendering::OutputTarget, source_recipe::SourcePixels,
};
use futures_util::{FutureExt, future::BoxFuture};
use std::sync::Arc;

#[cfg(all(test, feature = "render"))]
mod tests;

/// Evaluation starts when polled. A superseded graph can be discarded before
/// producing images, while a running render can finish across same-grid edits.
pub type ViewWork = BoxFuture<'static, Result<ViewImages, Error>>;

/// A viewport and, when only part of the photograph is visible, its matching Fit image.
#[derive(Clone)]
pub struct ViewImages {
    pub detail: Arc<DisplayFrame>,
    pub underlay: Option<Arc<DisplayFrame>>,
}

impl ViewImages {
    fn new(images: Vec<Arc<DisplayFrame>>) -> Self {
        let mut images = images.into_iter();
        Self {
            detail: images.next().expect("detail image product"),
            underlay: images.next(),
        }
    }
}

impl PreviewRenderer {
    /// One working grid without Fit support or a display attachment.
    pub async fn working_image(
        &self,
        source: &impl SourcePixels,
        capture: &PhotographRequest,
        frame: FrameRaster,
        endpoint: PreviewEndpoint,
    ) -> Result<crate::evaluation::Value, Error> {
        let spec = rendering::native_spec(source, frame)?;
        self.preview(endpoint)?
            .working(capture, source, &spec)
            .await
    }

    pub async fn working_view(
        &self,
        source: &impl SourcePixels,
        capture: &PhotographRequest,
        frame: FrameRaster,
        target: OutputTarget,
        fit_output: [u32; 2],
    ) -> Result<ViewWork, Error> {
        let request = rendering::Request::photograph(
            self.evaluation.clone(),
            source,
            self.preview(PreviewEndpoint::Display(target))?,
            capture,
            target,
            frame,
            fit_output,
        )
        .await?;
        let queue = self.queue.clone();
        Ok(async move { request.images(&queue).await.map(ViewImages::new) }.boxed())
    }

    /// A superseded viewport is useful only if it can be regraded without
    /// acquiring or producing inputs for a second grid.
    pub async fn regrade_view(
        &self,
        source: &impl SourcePixels,
        capture: &PhotographRequest,
        frame: FrameRaster,
        target: OutputTarget,
        fit_output: [u32; 2],
    ) -> Result<Option<ViewImages>, Error> {
        let request = rendering::Request::photograph(
            self.evaluation.clone(),
            source,
            self.preview(PreviewEndpoint::Display(target))?,
            capture,
            target,
            frame,
            fit_output,
        )
        .await?;
        Ok(request
            .resident_images(&self.queue)
            .await?
            .map(ViewImages::new))
    }
}
