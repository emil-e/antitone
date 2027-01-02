//! Render an authored original-sample calculation and write the prepared pixels.
#[cfg(test)]
use crate::export::ExrPrecision;
use crate::export_timing::timed;
#[cfg(test)]
use crate::frame_raster::FrameRaster;
#[cfg(test)]
use crate::rendering::OutputTarget;
use crate::{
    Error,
    export::{self, ImageSize, Layout, Overwrite, Plan, RenderTarget, Samples, SceneEncoding},
    geometry::Composition,
};
#[cfg(test)]
use crate::{
    grade::GradingSnapshot,
    processing::{FilmBaseline, InputSettings},
    render_fixture::RenderFixture,
    scan::LoadedCapture,
};
#[cfg(test)]
use authored::Format;
use glam::DVec3;
use std::{path::Path, sync::Arc};

mod area;
#[cfg(test)]
#[path = "../../../tests/support/output.rs"]
pub(crate) mod authored;
#[cfg(feature = "project")]
pub(crate) mod job;
#[cfg(all(feature = "project", feature = "render"))]
pub use job::PreparedExport;
#[cfg(all(test, target_os = "macos", feature = "export"))]
mod native_resources;
use crate::{evaluation, rendering::execution::OutputBlock};

#[cfg(all(test, target_os = "macos"))]
pub(crate) mod observation_clock;
#[cfg(all(test, target_os = "macos", feature = "export"))]
mod pipeline_tests;
#[cfg(all(test, target_os = "macos", feature = "export"))]
mod resource_tests;
#[cfg(test)]
pub(crate) mod tests;

/// The authored calculation must produce the linear RGB of the plan's render target:
/// target-linear for display output, or working AP1 for scene-linear output.
pub struct Request {
    pub definition: evaluation::Value,
    pub composition: Composition,
    pub plan: Plan,
}

/// Render, reconstruct and encode an already captured calculation.
pub fn write(
    context: &evaluation::Context,
    gpu: &crate::gpu::submission::Queue,
    request: Request,
    path: &Path,
    overwrite: Overwrite,
) -> Result<(), Error> {
    write_checked(context, gpu, request, path, overwrite, || Ok(()))
}

/// Execute with cooperative stop checks before bounded work and destination publication.
pub fn write_checked(
    context: &evaluation::Context,
    gpu: &crate::gpu::submission::Queue,
    request: Request,
    path: &Path,
    overwrite: Overwrite,
    check: impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    area::write_calculation(context, gpu, request, (path, overwrite), check).map(|_| ())
}

#[cfg(test)]
fn authored_area(
    renderer: &RenderFixture,
    device: &wgpu::Device,
    gpu: &crate::gpu::submission::Queue,
    request: authored::Request<'_>,
    destination: (&Path, Overwrite),
    check: impl FnMut() -> Result<(), Error>,
) -> Result<crate::rendering::execution::Stats, Error> {
    let request = request.calculation(renderer, device)?;
    area::write_calculation(renderer.evaluation(), gpu, request, destination, check)
}

fn encode_with_checked(
    composition: Composition,
    band_height: u32,
    plan: Plan,
    destination: (&Path, Overwrite),
    mut next: impl FnMut() -> Result<Option<(evaluation::CellRegion, OutputBlock)>, Error>,
    before_publish: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let [width, height] = composition.size();
    let layout = plan.format().layout();
    let scene = match layout {
        Layout::Float(precision) => Some(SceneEncoding::new(precision)),
        Layout::Rgb8 | Layout::Rgb16 => None,
    };
    let size = ImageSize { width, height };
    let block = || {
        let (region, block) = next()?.ok_or(Error::InvalidParameter("incomplete export band"))?;
        let [x, y, width, height]: [u32; 4] = region.try_into()?;
        let samples = match (plan.target(), layout, block) {
            (
                RenderTarget::Display(target),
                Layout::Rgb8,
                OutputBlock::Rgb8 {
                    target: encoded_target,
                    pixels,
                },
            ) if encoded_target == target => Ok(Samples::Rgb8(pixels)),
            (
                RenderTarget::Display(target),
                Layout::Rgb16,
                OutputBlock::Rgb16 {
                    target: encoded_target,
                    pixels,
                },
            ) if encoded_target == target => Ok(Samples::Rgb16(pixels)),
            (RenderTarget::SceneLinearAp0, Layout::Float(_), OutputBlock::Linear(pixels)) => {
                let scene = scene.as_ref().expect("scene encoding");
                timed!(WorkingPack, scene.pack(pixels.iter().map(linear_readback)))
            }
            _ => Err(Error::Gpu("unexpected output representation".into())),
        }?;
        Ok(export::Block {
            origin: [x, y],
            extent: [width, height],
            samples,
        })
    };
    export::write_blocks(plan, destination, size, band_height, block, before_publish)
}

fn linear_readback(pixel: &[f32; 4]) -> Result<DVec3, Error> {
    if pixel[3] < 0. || pixel.iter().any(|v| !v.is_finite()) {
        return Err(Error::Gpu(format!(
            "export reconstruction invalid contributing input/support marker={}",
            pixel[3]
        )));
    }
    Ok(DVec3::new(
        f64::from(pixel[0]),
        f64::from(pixel[1]),
        f64::from(pixel[2]),
    ))
}

#[cfg(all(test, target_os = "macos"))]
mod packing_tests;
