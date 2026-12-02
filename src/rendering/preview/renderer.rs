//! Device resources shared by preview jobs.

use crate::{
    Error,
    evaluation::Context,
    gpu::submission::Queue,
    photographic::stages::{display_rendering::Targets, look::Looks},
};
use std::sync::{Arc, OnceLock};

pub(crate) struct PreviewRenderer {
    pub(crate) evaluation: Context,
    pub(crate) queue: Queue,
    pub(crate) looks: Arc<Looks>,
    targets: OnceLock<Result<Arc<Targets>, Error>>,
    proxy_kernels: OnceLock<Result<Arc<super::view::ViewKernels>, Error>>,
}

impl PreviewRenderer {
    pub(crate) fn new(evaluation: Context, queue: Queue, looks: Arc<Looks>) -> Arc<Self> {
        Arc::new(Self {
            evaluation,
            queue,
            looks,
            targets: OnceLock::new(),
            proxy_kernels: OnceLock::new(),
        })
    }

    pub(crate) fn targets(&self) -> Result<Arc<Targets>, Error> {
        self.targets
            .get_or_init(|| {
                pollster::block_on(Targets::new(self.evaluation.device(), &self.queue))
                    .map(Arc::new)
            })
            .clone()
    }

    #[cfg(feature = "editor")]
    pub(crate) fn start_targets(self: &Arc<Self>) {
        let renderer = self.clone();
        std::thread::spawn(move || {
            let _ = renderer.targets();
        });
    }

    #[cfg(all(test, feature = "editor"))]
    pub(crate) fn targets_initialized(&self) -> bool {
        self.targets.get().is_some_and(Result::is_ok)
    }

    #[cfg(all(test, feature = "editor"))]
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
pub(crate) use sampled::SampledPreview;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn required_targets_do_not_precompile_preview_programs() {
        let (device, queue) = crate::gpu::test_device();
        let evaluation = Context::new(&device, Default::default());
        let renderer =
            PreviewRenderer::new(evaluation.clone(), queue, Arc::new(Looks::new(&device)));

        #[cfg(feature = "editor")]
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
