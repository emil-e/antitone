//! Device resources shared by preview jobs.

use super::PreviewEndpoint;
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

    fn preview(&self, endpoint: PreviewEndpoint) -> Result<Preview<'_>, Error> {
        Ok(Preview {
            limits: &self.limits,
            corrections: &self.corrections,
            display: match endpoint {
                PreviewEndpoint::Graded => None,
                PreviewEndpoint::Display(target) => {
                    Some((&self.looks, self.targets()?.get(target)))
                }
            },
        })
    }

    /// Graded original samples for diagnostic patches, including repairs and denoising.
    pub fn graded_positive(
        &self,
        source: &impl crate::source_recipe::SourcePixels,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<crate::evaluation::Value, Error> {
        let field = self.corrections.gpu(recipe.neutral.source.correction())?;
        let light = recipe.neutral.source.original(source, field.clone())?;
        composition::graded(
            &self.limits,
            composition::Measurements::Original(light),
            field,
            recipe,
            composition::Finish::SampleGrid,
        )
    }

    /// Original-grid exports require every selected treatment, independently
    /// of whether the output also needs a display transform.
    #[cfg(feature = "export")]
    pub(crate) async fn export_scene(
        &self,
        light: crate::evaluation::Value,
        field: Option<Arc<crate::photographic::stages::flat_field::GpuFlatField>>,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<crate::evaluation::Value, Error> {
        composition::photograph(
            &self.limits,
            composition::Measurements::Original(light),
            field,
            recipe,
            composition::Finish::SampleGrid,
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
    fn working_inspection_submits_on_the_supplied_queue_and_applies_flat_field() {
        use crate::flat_field::FlatField;
        use crate::frame_raster::FrameRaster;
        use crate::geometry::Composition;
        use crate::photographic::parameters::ProcessingParameters;
        use crate::rendering::{
            OutputTarget,
            preview::{PhotographRequest, readback::image_pixels},
        };
        use std::sync::atomic::{AtomicBool, Ordering};

        let (device, queue) = crate::gpu::test_device();
        let renderer = PreviewRenderer::new(
            Context::new(&device, Default::default()),
            queue.clone(),
            Arc::new(Looks::new(&device)),
        );
        let file = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
        let raw = crate::scan::LoadedCapture::open(file.path()).unwrap();
        let area = raw.area();
        let composition = Composition::new(area, Default::default(), Default::default()).unwrap();
        let frame = FrameRaster {
            output: [16, 16],
            ..FrameRaster::full(composition).unwrap()
        };
        let render = |map| {
            let capture = PhotographRequest::inspection(ProcessingParameters::source())
                .unwrap()
                .with_inspection_correction(map);
            let work = pollster::block_on(renderer.working_view(
                &raw,
                &capture,
                frame,
                OutputTarget::Srgb,
                frame.output,
            ))
            .unwrap();
            let submitted = Arc::new(AtomicBool::new(false));
            let observed = submitted.clone();
            let _observation = queue.observe_submissions(move || {
                observed.store(true, Ordering::Relaxed);
            });
            let detail = pollster::block_on(work).unwrap().detail;
            assert!(submitted.load(Ordering::Relaxed));
            assert_eq!(detail.frame(), frame);
            image_pixels(&device, &queue, detail.texture())[8 * 16 + 8][1]
        };

        let map = FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![glam::DVec3::splat(1.5); 4],
        )
        .unwrap();
        let plain = render(None);
        let corrected = render(Some(Arc::new(map)));
        assert!(plain > 0. && corrected > plain, "{plain} → {corrected}");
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
