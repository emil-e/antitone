//! Device resources shared by preview jobs.

use crate::{
    Error,
    evaluation::Context,
    gpu::submission::Queue,
    photographic::stages::{display_rendering::Targets, look::Looks},
};
use std::sync::{Arc, OnceLock};

pub struct PreviewRenderer {
    pub(crate) evaluation: Context,
    pub(crate) queue: Queue,
    pub(crate) looks: Arc<Looks>,
    targets: OnceLock<Result<Arc<Targets>, Error>>,
    proxy_kernels: OnceLock<Result<Arc<super::view::ViewKernels>, Error>>,
}

impl PreviewRenderer {
    pub fn new(evaluation: Context, queue: Queue, looks: Arc<Looks>) -> Arc<Self> {
        Arc::new(Self {
            evaluation,
            queue,
            looks,
            targets: OnceLock::new(),
            proxy_kernels: OnceLock::new(),
        })
    }

    /// Reconstruct and render original samples for the complete captured tool view.
    pub fn reconstruct_original(
        &self,
        source: super::NativePreview<'_>,
        capture: &super::PhotographRequest,
        target: crate::rendering::OutputTarget,
        view: super::OriginalViewRequest,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Arc<super::DisplayFrame>>, Error> {
        if cancelled() {
            return Ok(None);
        }
        let targets = self.targets()?;
        let device = self.evaluation.device();
        let original = capture.original(
            &device.limits(),
            source.developed,
            source.reference_ev,
            source.correction,
            &self.looks,
            targets.get(target),
        )?;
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
            .with_identity(crate::acquisition::camera::identity::Identity::camera(
                source.developed.identity(),
            ));
        crate::refinement::refine_definition(
            &self.evaluation,
            device,
            &self.queue,
            original,
            (target, view),
            cancelled,
        )
        .map(|texture| {
            texture
                .map(|image| super::DisplayFrame::reference(image, spec, capture.clone(), target))
        })
    }

    pub fn developed_proxy(
        &self,
        source: &crate::scan::DevelopedSource,
        maximum_edge: u32,
    ) -> Result<super::GpuProxy, Error> {
        let (width, height, samples) = source.preview_source(maximum_edge)?;
        let area = source.area();
        let size = [width, height];
        super::GpuProxy::new_continuous(
            self.evaluation.clone(),
            self.looks.clone(),
            self.targets()?,
            size,
            &samples,
            source.camera_to_ap1(),
            crate::acquisition::camera::SourceGeometry::new(
                [area.x, area.y, area.width, area.height],
                size,
            )?,
        )?
        .with_identity(crate::acquisition::camera::identity::Identity::camera(
            source.identity(),
        ))
    }

    pub fn camera_proxy(
        &self,
        pixels: &Arc<crate::scan::CameraPixels>,
        source_area: [u32; 4],
    ) -> Result<super::GpuProxy, Error> {
        let targets = self.targets()?;
        let size = pixels.dimensions();
        super::GpuProxy::new_continuous(
            self.evaluation.clone(),
            self.looks.clone(),
            targets,
            size,
            &pixels.pixels,
            pixels.matrix,
            crate::acquisition::camera::SourceGeometry::new(source_area, size)?,
        )?
        .with_identity(crate::acquisition::camera::identity::Identity::proxy(
            pixels,
        ))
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

mod sampled;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_reconstruction_submits_on_the_supplied_queue() {
        use crate::photographic::parameters::ProcessingParameters;
        use crate::rendering::{
            OutputTarget,
            preview::{NativePreview, OriginalViewRequest, PhotographRequest},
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
        let (encoded, encoding) = mpsc::channel();
        let (completed, result) = mpsc::channel();
        queue.observe_encoded_resources(Arc::new(move || {
            let _ = encoded.send(());
        }));
        std::thread::scope(|scope| {
            queue.hold_submission_lock(|| {
                scope.spawn(move || {
                    completed
                        .send(renderer.reconstruct_original(
                            NativePreview {
                                developed: &developed,
                                reference_ev: None,
                                correction: None,
                            },
                            &capture,
                            OutputTarget::Srgb,
                            view,
                            || false,
                        ))
                        .unwrap();
                });
                encoding.recv_timeout(Duration::from_secs(15)).unwrap();
                assert!(matches!(result.try_recv(), Err(mpsc::TryRecvError::Empty)));
            });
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
        assert_eq!(evaluation.programs.len(), 0);
    }
}
