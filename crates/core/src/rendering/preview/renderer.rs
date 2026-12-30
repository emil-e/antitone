//! Device resources shared by preview jobs.

use crate::{
    Error,
    evaluation::Context,
    gpu::submission::Queue,
    photographic::{
        graph::composition::{self, Fidelity, preview::Preview},
        stages::{display_rendering::Targets, flat_field::resources::Cache, look::Looks},
    },
};
use std::sync::Arc;

mod proxy;
mod thumbnail;
mod working;

pub use thumbnail::{FinishedThumbnail, ThumbnailCalculation};
pub use working::{ViewImages, ViewWork};

pub struct PreviewRenderer {
    evaluation: Context,
    limits: wgpu::Limits,
    queue: Queue,
    looks: Arc<Looks>,
    corrections: Arc<Cache>,
    targets: Result<Arc<Targets>, Error>,
}

impl PreviewRenderer {
    pub fn new(evaluation: Context, queue: Queue, looks: Arc<Looks>) -> Arc<Self> {
        let corrections = Arc::new(Cache::new(evaluation.device()));
        // Only display requests depend on successful transform preparation.
        let targets = pollster::block_on(Targets::new(evaluation.device(), &queue)).map(Arc::new);
        Arc::new(Self {
            limits: evaluation.device().limits(),
            evaluation,
            queue,
            looks,
            corrections,
            targets,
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

    fn preview(&self, target: crate::rendering::OutputTarget) -> Result<Preview<'_>, Error> {
        Ok(Preview {
            limits: &self.limits,
            corrections: &self.corrections,
            looks: &self.looks,
            target: self.targets()?.get(target),
        })
    }

    /// Compose the captured tool view and return its blocking reconstruction job.
    pub async fn original_view(
        self: &Arc<Self>,
        source: &Arc<crate::scan::CapturedSource>,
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
        let original = self.preview(target)?.original(capture, source).await?;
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

    /// Graded original samples for diagnostic patches, including repairs and denoising.
    pub fn graded_positive(
        &self,
        source: &Arc<crate::scan::CapturedSource>,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<crate::evaluation::Value, Error> {
        composition::graded(
            &self.limits,
            composition::Camera::Capture(source),
            self.corrections.gpu(recipe.neutral.correction())?,
            recipe,
            composition::Finish::CameraGrid,
        )
    }

    /// Original-grid exports require every selected treatment, independently
    /// of whether the output also needs a display transform.
    #[cfg(feature = "export")]
    pub(crate) async fn export_scene(
        &self,
        source: &Arc<crate::scan::CapturedSource>,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<crate::evaluation::Value, Error> {
        composition::photograph(
            &self.limits,
            composition::Camera::Capture(source),
            self.corrections.gpu(recipe.neutral.correction())?,
            recipe,
            composition::Finish::CameraGrid,
            &self.looks,
            Fidelity::RequireAll,
        )
        .await
    }

    /// Check what is already known, including projects opened without a device.
    pub fn treatment_issue(
        renderer: Option<&Self>,
        treatments: &crate::colour_treatments::Treatments,
    ) -> Option<super::TreatmentIssue> {
        composition::treatment_issue(treatments, renderer.map(|renderer| renderer.looks.as_ref()))
    }

    /// Source inspection has no creative treatments. A positive may still show an earlier edit.
    pub fn preview_issue(&self, frame: &super::DisplayFrame) -> Option<super::TreatmentIssue> {
        Self::treatment_issue(Some(self), &frame.capture().recipe()?.treatments)
    }

    /// Finish a tool-adjusted positive using the same treatment policy as the canvas.
    pub async fn preview_scene(
        &self,
        image: crate::evaluation::Value,
        treatments: &crate::colour_treatments::Treatments,
    ) -> Result<crate::evaluation::Value, Error> {
        composition::apply_treatments(image, treatments, &self.looks, Fidelity::AllowOmissions)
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
        self.finish_submission(&frame.completion(), cancelled)
    }

    fn finish_submission(
        &self,
        completion: &crate::evaluation::Completion,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, Error> {
        let device = self.evaluation.device();
        while completion.in_flight() {
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|error| Error::Gpu(error.to_string()))?;
            if cancelled() {
                return Ok(false);
            }
        }
        Ok(!cancelled())
    }

    pub fn targets(&self) -> Result<&Arc<Targets>, Error> {
        self.targets.as_ref().map_err(Clone::clone)
    }

    #[cfg(test)]
    pub(crate) fn with_target_failure(mut self: Arc<Self>, error: Error) -> Arc<Self> {
        Arc::get_mut(&mut self).unwrap().targets = Err(error);
        self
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
        let raw = crate::scan::CapturedSource::open(file.path()).unwrap();
        let capture = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
        let view = OriginalViewRequest {
            area: raw.area(),
            output: [16, 16],
            frame: None,
        };
        let (submitted, submissions) = mpsc::channel();
        let (completed, result) = mpsc::channel();
        let _submissions_observation = queue.observe_submissions(move || {
            let _ = submitted.send(());
        });
        std::thread::scope(|scope| {
            scope.spawn(move || {
                completed
                    .send(pollster::block_on(renderer.original_view(
                        &raw,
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
    fn renderer_construction_prepares_transforms_without_compiling_preview_programs() {
        let (device, queue) = crate::gpu::test_device();
        let evaluation = Context::new(&device, Default::default());
        let renderer =
            PreviewRenderer::new(evaluation.clone(), queue, Arc::new(Looks::new(&device)));

        renderer.targets().unwrap();
        assert_eq!(evaluation.compiled_program_count(), 0);
    }
}
