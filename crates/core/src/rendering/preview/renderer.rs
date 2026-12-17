//! Device resources shared by preview jobs.

use crate::{
    Error,
    evaluation::Context,
    gpu::submission::Queue,
    photographic::{
        graph::composition::preview::Preview,
        stages::{
            display_rendering::{Target, Targets},
            flat_field::resources::Cache,
            look::Looks,
        },
    },
};
use std::sync::{Arc, OnceLock};

mod proxy;
mod thumbnail;
mod working;

pub use proxy::GpuProxy;
pub use thumbnail::{FinishedThumbnail, ThumbnailCalculation, ThumbnailSource};
pub use working::{PreparedView, ViewImages, ViewProduction, ViewWork};

pub struct PreviewRenderer {
    evaluation: Context,
    limits: wgpu::Limits,
    queue: Queue,
    looks: Arc<Looks>,
    corrections: Arc<Cache>,
    targets: OnceLock<Result<Arc<Targets>, Error>>,
}

impl PreviewRenderer {
    pub fn new(evaluation: Context, queue: Queue, looks: Arc<Looks>) -> Arc<Self> {
        let corrections = Arc::new(Cache::new(evaluation.device()));
        Arc::new(Self {
            limits: evaluation.device().limits(),
            evaluation,
            queue,
            looks,
            corrections,
            targets: OnceLock::new(),
        })
    }

    /// Release idle colour resources under pressure, without disturbing live calculations.
    pub fn set_look_retention(&self, enabled: bool) {
        self.looks.set_retention(enabled);
    }

    pub fn evaluation(&self) -> &Context {
        &self.evaluation
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    pub fn corrections(&self) -> &Arc<Cache> {
        &self.corrections
    }

    fn preview<'a>(&'a self, target: &'a Target) -> Preview<'a> {
        Preview {
            limits: &self.limits,
            corrections: &self.corrections,
            looks: &self.looks,
            target,
        }
    }

    // Startup may still be preparing the transforms when the first paint asks for them.
    async fn preview_targets(self: &Arc<Self>) -> Result<Arc<Targets>, Error> {
        if let Some(targets) = self.targets.get() {
            return targets.clone();
        }
        let renderer = self.clone();
        crate::background::run(move |_| renderer.targets())
            .await
            .map_err(|_| Error::Gpu("Display preparation worker panicked".into()))?
    }

    /// Compose the captured tool view and return its blocking reconstruction job.
    pub async fn original_view(
        self: &Arc<Self>,
        source: &Arc<crate::scan::DevelopedSource>,
        capture: &super::PhotographRequest,
        target: crate::rendering::OutputTarget,
        view: super::OriginalViewRequest,
    ) -> Result<
        impl FnOnce(
            crate::cancellation::Cancellation,
        ) -> Result<Option<Arc<super::DisplayFrame>>, Error>
        + use<>,
        Error,
    > {
        let targets = self.preview_targets().await?;
        let original = self
            .preview(targets.get(target))
            .original(capture, source)
            .await?;
        let renderer = self.clone();
        let capture = capture.clone();
        let identity = crate::photographic::camera::identity::Identity::camera(source.identity());
        Ok(move |stop: crate::cancellation::Cancellation| {
            let frame = match view.frame {
                Some(frame) => frame,
                None => {
                    let composition = crate::geometry::Composition::new(
                        view.area,
                        Default::default(),
                        Default::default(),
                    )?;
                    let mut frame = crate::frame_raster::FrameRaster::full(composition)?;
                    frame.output = view.output;
                    frame
                }
            };
            let spec = crate::photographic::graph::view_source::SourceRequest::for_frame(frame)?
                .with_identity(identity);
            crate::refinement::refine_definition(
                &renderer.evaluation,
                renderer.evaluation.device(),
                &renderer.queue,
                original,
                (target, view),
                || stop.is_cancelled(),
            )
            .map(|texture| {
                texture.map(|image| super::DisplayFrame::reference(image, spec, capture, target))
            })
        })
    }

    /// The processed native raster before display, for original-sample inspection.
    pub fn processed_originals(
        &self,
        source: &Arc<crate::scan::DevelopedSource>,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<crate::evaluation::Value, Error> {
        crate::photographic::graph::composition::native_originals(
            self.evaluation.device(),
            &self.corrections,
            source,
            recipe,
        )
    }

    /// Check what is already known, including projects opened without a device.
    pub fn display_issue(
        renderer: Option<&Self>,
        treatments: &crate::colour_treatments::Treatments,
    ) -> Option<super::DisplayIssue> {
        crate::photographic::graph::composition::display_issue(
            treatments,
            renderer.map(|renderer| renderer.looks.as_ref()),
        )
    }

    /// Source inspection has no display effects. A positive may still show an earlier edit.
    pub fn preview_issue(&self, frame: &super::DisplayFrame) -> Option<super::DisplayIssue> {
        Self::display_issue(Some(self), &frame.capture().recipe()?.luts)
    }

    pub async fn display_output(
        &self,
        image: crate::evaluation::Value,
        luts: &crate::colour_treatments::Treatments,
        target: crate::rendering::OutputTarget,
    ) -> Result<crate::evaluation::Value, Error> {
        crate::photographic::graph::composition::display(
            image,
            luts,
            &self.looks,
            self.targets()?.get(target),
            crate::photographic::graph::composition::Fidelity::AllowOmissions,
        )
        .await
    }

    /// Complete a background product without involving a desktop paint pass.
    pub fn finish_frame(
        &self,
        frame: &Arc<super::DisplayFrame>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        let device = self.evaluation.device();
        frame.ensure_submitted(device, &self.queue, &|| {});
        while frame.in_flight() {
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|error| Error::Gpu(error.to_string()))?;
            if cancelled() {
                return Ok(false);
            }
        }
        Ok(!cancelled())
    }

    #[cfg(feature = "export")]
    pub(crate) fn display_resources(&self) -> Result<(&Looks, Arc<Targets>), Error> {
        Ok((&self.looks, self.targets()?))
    }

    pub fn targets(&self) -> Result<Arc<Targets>, Error> {
        self.targets
            .get_or_init(|| {
                pollster::block_on(Targets::new(self.evaluation.device(), &self.queue))
                    .map(Arc::new)
            })
            .clone()
    }

    pub fn start_targets(self: &Arc<Self>) {
        let renderer = self.clone();
        std::thread::spawn(move || {
            let _ = renderer.targets();
        });
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fn targets_initialized(&self) -> bool {
        self.targets.get().is_some_and(Result::is_ok)
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fn with_target_failure(&self, error: Error) -> Arc<Self> {
        let renderer = Self::new(
            self.evaluation.clone(),
            self.queue.clone(),
            self.looks.clone(),
        );
        renderer.targets.set(Err(error)).ok();
        renderer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_reconstruction_submits_on_the_supplied_queue() {
        use crate::photographic::parameters::ProcessingParameters;
        use crate::rendering::{
            OutputTarget,
            preview::{OriginalViewRequest, PhotographRequest},
        };
        use std::{sync::mpsc, time::Duration};

        let (device, queue) = crate::gpu::test_device();
        let renderer = PreviewRenderer::new(
            Context::new(&device, Default::default()),
            queue.clone(),
            Arc::new(Looks::new(&device)),
        );
        let file = crate::raw::fixture::bayer_dng();
        let developed = Arc::new(crate::scan::DevelopedSource::open(file.path(), None).unwrap());
        let capture = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
        let view = OriginalViewRequest {
            area: developed.area(),
            output: [16, 16],
            frame: None,
        };
        renderer.targets().unwrap();
        let (submitted, submissions) = mpsc::channel();
        let (completed, result) = mpsc::channel();
        let _submissions_observation = queue.observe_submissions(move || {
            let _ = submitted.send(());
        });
        std::thread::scope(|scope| {
            scope.spawn(move || {
                completed
                    .send(pollster::block_on(renderer.original_view(
                        &developed,
                        &capture,
                        OutputTarget::Srgb,
                        view,
                    ))
                    .unwrap()(Default::default()))
                    .unwrap();
            });
            submissions.recv_timeout(Duration::from_secs(15)).unwrap();
            let frame = result
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(frame.frame().output, view.output);
        });
    }

    #[test]
    fn required_targets_do_not_precompile_preview_programs() {
        let (device, queue) = crate::gpu::test_device();
        let evaluation = Context::new(&device, Default::default());
        let renderer =
            PreviewRenderer::new(evaluation.clone(), queue, Arc::new(Looks::new(&device)));

        #[cfg(all(
            feature = "gpu",
            feature = "raw",
            feature = "project",
            feature = "render"
        ))]
        {
            renderer.start_targets();
            let timeout = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !renderer.targets_initialized() && std::time::Instant::now() < timeout {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(
                renderer.targets_initialized(),
                "startup must prepare targets without demand"
            );
        }
        let targets = renderer.targets().unwrap();
        assert!(Arc::ptr_eq(&targets, &renderer.targets().unwrap()));
        assert_eq!(evaluation.compiled_program_count(), 0);
    }
}
