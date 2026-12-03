use crate::Error;
#[cfg(all(test, feature = "ocio-reference", target_os = "macos"))]
mod adjustment_layers;
mod regional;
#[cfg(all(test, feature = "ocio-reference", target_os = "macos"))]
mod tests;

#[cfg(test)]
mod native_comparison_tests;
#[cfg(test)]
mod native_lifetime_tests;
#[cfg(test)]
use crate::photographic::stages::flat_field::GpuFlatField;
#[cfg(test)]
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::OutputTarget;
use crate::rendering::preview::DisplayTexture;
#[cfg(test)]
use crate::scan::DevelopedSource;
pub use regional::Demand as ViewRequest;
use std::sync::Arc;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn refine(
    renderer: &Arc<crate::render_fixture::RenderFixture>,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    (source, field, reference_ev): (
        &Arc<DevelopedSource>,
        Option<Arc<GpuFlatField>>,
        Option<f64>,
    ),
    parameters: impl Into<AuthoredPhotograph>,
    target: OutputTarget,
    (generation, expected): (&AtomicU64, u64),
    view: ViewRequest,
) -> Result<Option<Arc<DisplayTexture>>, Error> {
    refine_cancellable(
        renderer,
        device,
        queue,
        (source, field, reference_ev),
        parameters,
        (target, view),
        || generation.load(Ordering::Relaxed) != expected,
    )
}

#[cfg(test)]
pub(crate) fn refine_cancellable(
    renderer: &Arc<crate::render_fixture::RenderFixture>,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    (source, field, reference_ev): (
        &Arc<DevelopedSource>,
        Option<Arc<GpuFlatField>>,
        Option<f64>,
    ),
    parameters: impl Into<AuthoredPhotograph>,
    (target, view): (OutputTarget, ViewRequest),
    cancelled: impl Fn() -> bool,
) -> Result<Option<Arc<DisplayTexture>>, Error> {
    let input = parameters.into();
    if cancelled() {
        return Ok(None);
    }
    source.validate_area(view.area)?;
    let root = crate::photographic::graph::authoring::original_chain(
        &device.limits(),
        source,
        reference_ev,
        field,
        &input,
        renderer.looks(),
        renderer.drt(target),
    )?;
    refine_definition(
        renderer.evaluation(),
        device,
        queue,
        root,
        (target, view),
        cancelled,
    )
}

pub(crate) fn refine_definition(
    evaluation: &crate::evaluation::Context,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    original: crate::evaluation::Value,
    (target, view): (OutputTarget, ViewRequest),
    cancelled: impl Fn() -> bool,
) -> Result<Option<Arc<DisplayTexture>>, Error> {
    if cancelled() {
        return Ok(None);
    }
    let root = regional::definition(original, view)?;
    let output = pollster::block_on(DisplayTexture::new(
        device,
        view.output[0],
        view.output[1],
        target,
    ))?;
    let Some(()) = regional::execute(evaluation, device, queue, root, &output.linear, cancelled)?
    else {
        return Ok(None);
    };
    Ok(Some(Arc::new(output)))
}
