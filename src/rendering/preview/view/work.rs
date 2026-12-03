use super::{DisplayFrame, PhotographRequest, PreparedRaster, ViewKernels, rendering};
use crate::{
    Error,
    evaluation::{Context, EvaluationRun},
    frame_raster::FrameRaster,
    gpu::submission::Queue,
    photographic::stages::{display_rendering as drt, flat_field::GpuFlatField, look::Looks},
    scan::DevelopedSource,
};
use std::sync::Arc;

#[cfg(all(test, feature = "render"))]
mod tests;

/// The immutable native input and its reference/correction for a preview calculation.
pub struct NativePreview<'a> {
    pub developed: &'a Arc<DevelopedSource>,
    pub reference_ev: Option<f64>,
    pub correction: Option<Arc<GpuFlatField>>,
}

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
        context: Context,
        kernels: Arc<ViewKernels>,
        source: NativePreview<'_>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        display: (&Looks, &drt::Target),
        previous: Option<&PreparedView>,
    ) -> Result<Self, Error> {
        let (looks, transform) = display;
        let request = rendering::Request::photograph(
            context,
            kernels,
            source.developed,
            source.reference_ev,
            source.correction,
            rendering::Intent {
                capture,
                frame,
                looks,
                transform,
            },
            previous.map(|view| &view.raster.spec),
        )?;
        Ok(Self {
            request,
            capture: capture.clone(),
            target: transform.output_target(),
        })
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
        source: NativePreview<'_>,
        capture: &PhotographRequest,
        frame: FrameRaster,
        display: (&Looks, &drt::Target),
    ) -> Result<ViewWork, Error> {
        ViewWork::new(
            self.raster.context().clone(),
            self.raster.kernels().clone(),
            source,
            capture,
            frame,
            display,
            Some(self),
        )
    }

    pub fn evict_optional(&self) {
        self.raster.context().evict_optional();
    }
}
