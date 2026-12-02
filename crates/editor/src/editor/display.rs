//! Per-device fixtures for editor rendering tests.

use crate::{
    Error, evaluation::Context, gpu::submission::Queue, photographic::stages::look::Looks,
    rendering::preview::PreviewRenderer,
};
use std::sync::{Arc, OnceLock};

pub(crate) struct DisplayFixture {
    evaluation: Context,
    looks: Arc<Looks>,
    renderer: OnceLock<Arc<PreviewRenderer>>,
}

impl DisplayFixture {
    pub(crate) fn for_device(device: &wgpu::Device) -> Self {
        Self {
            evaluation: Context::new(device, Default::default()),
            looks: Arc::new(Looks::new(device)),
            renderer: OnceLock::new(),
        }
    }

    pub(crate) fn evaluation(&self) -> &Context {
        &self.evaluation
    }

    pub(crate) fn looks(&self) -> &Arc<Looks> {
        &self.looks
    }

    pub(crate) fn renderer(&self, queue: &Queue) -> Arc<PreviewRenderer> {
        self.renderer
            .get_or_init(|| {
                PreviewRenderer::new(self.evaluation.clone(), queue.clone(), self.looks.clone())
            })
            .clone()
    }

    pub(crate) fn require_device(&self, device: &wgpu::Device) -> Result<(), Error> {
        if self.evaluation.device() != device {
            return Err(Error::InvalidParameter(
                "fixture belongs to a different GPU device",
            ));
        }
        Ok(())
    }

    pub(crate) fn get(
        &self,
        device: &wgpu::Device,
        queue: &Queue,
    ) -> Result<Arc<crate::render_fixture::RenderFixture>, Error> {
        self.require_device(device)?;
        Ok(Arc::new(crate::render_fixture::RenderFixture {
            drt: self.renderer(queue).targets()?,
            looks: self.looks.clone(),
            evaluation: self.evaluation.clone(),
        }))
    }
}
