//! Test fixture for comparing working views with display rendering before reconstruction.

use crate::Error;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::OutputTarget;
use crate::rendering::preview::DisplayTexture;
use crate::scan::CapturedSource;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(all(feature = "ocio-reference", target_os = "macos"))]
mod adjustment_layers;
mod native_comparison_tests;
mod regional;
#[cfg(all(feature = "ocio-reference", target_os = "macos"))]
mod tests;

pub(crate) use regional::Demand as ViewRequest;

#[allow(clippy::too_many_arguments)]
pub(crate) fn refine(
    renderer: &Arc<crate::render_fixture::RenderFixture>,
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    (source, field, reference_ev): (&Arc<CapturedSource>, Option<Arc<GpuFlatField>>, Option<f64>),
    parameters: impl Into<AuthoredPhotograph>,
    target: OutputTarget,
    (generation, expected): (&AtomicU64, u64),
    view: ViewRequest,
) -> Result<Option<Arc<DisplayTexture>>, Error> {
    let cancelled = || generation.load(Ordering::Relaxed) != expected;
    if cancelled() {
        return Ok(None);
    }
    source.validate_area(view.area)?;
    let input = parameters.into();
    let original = crate::photographic::graph::authoring::original_chain(
        source,
        reference_ev,
        field,
        &input,
        renderer.looks(),
        renderer.drt(target),
    )?;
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
    let Some(()) = regional::execute(
        renderer.evaluation(),
        device,
        queue,
        root,
        &output.linear,
        cancelled,
    )?
    else {
        return Ok(None);
    };
    Ok(Some(Arc::new(output)))
}
